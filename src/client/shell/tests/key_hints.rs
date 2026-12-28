use super::*;
use crate::app::state::Palette;
use crate::terminal_theme::RgbColor;
use std::time::{Duration, Instant};
use unicode_width::UnicodeWidthStr;

const DELAY: Duration = Duration::from_millis(600);
/// "shift+tab" and "open notification target" are the widest defaults.
const KEY_WIDTH: u16 = 9;
const COLUMN: u16 = KEY_WIDTH + 24 + 3;

fn client(toml: &str) -> ClientShellState {
    let config: Config = toml::from_str(toml).unwrap();
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state
}

/// Presses the prefix and moves the clock to the moment the list is due.
fn show_hints(state: &mut ClientShellState) {
    state.handle_input_bytes(b"\x02");
    let due = state.key_hints_deadline.expect("list is scheduled");
    assert!(state.tick_key_hints(due));
}

/// Everything the list changes on screen, or None when it draws nothing.
fn drawn(state: &mut ClientShellState, cols: u16, rows: u16) -> Option<Rect> {
    let visible = state.key_hints_visible;
    let with = state.compose(cols, rows).expect("frame");
    state.key_hints_visible = false;
    let without = state.compose(cols, rows).expect("frame without the list");
    state.key_hints_visible = visible;
    let changed = with
        .cells
        .iter()
        .zip(&without.cells)
        .enumerate()
        .filter(|(_, (with, without))| with != without)
        .map(|(index, _)| {
            let index = index as u16;
            (index % cols, index / cols)
        })
        .collect::<Vec<_>>();
    let left = changed.iter().map(|cell| cell.0).min()?;
    let right = changed.iter().map(|cell| cell.0).max()?;
    let top = changed.iter().map(|cell| cell.1).min()?;
    let bottom = changed.iter().map(|cell| cell.1).max()?;
    Some(Rect::new(left, top, right - left + 1, bottom - top + 1))
}

/// The entries drawn in an area of this size, in reading order.
fn listed(toml: &str, width: u16, height: u16) -> Vec<String> {
    let config = client(toml).config;
    let area = Rect::new(0, 0, width, height);
    let mut buffer = Buffer::empty(area);
    let Some(rect) = render::render_key_hints(&mut buffer, area, &config.keybinds, &config.palette)
    else {
        return Vec::new();
    };
    assert_eq!((rect.width - 2) % COLUMN, 0);
    let mut entries = Vec::new();
    for column in 0..(rect.width - 2) / COLUMN {
        for y in rect.y + 1..rect.bottom() - 1 {
            let text = (0..COLUMN)
                .map(|x| buffer[(rect.x + 1 + column * COLUMN + x, y)].symbol())
                .collect::<String>();
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if !text.is_empty() {
                entries.push(text);
            }
        }
    }
    entries
}

#[test]
fn a_key_after_the_prefix_does_the_same_before_and_after_the_list_shows() {
    for (ms, shown) in [
        (100, false),
        (590, false),
        (599, false),
        (600, true),
        (610, true),
    ] {
        for key in ["=", "v", "?", "~", "\x1b", "\x02"] {
            let mut state = client("");
            let mut without_list = client("[ui]\nkey_hints = false");
            let before = Instant::now();
            let pressed = state.handle_input_bytes(b"\x02");
            let after = Instant::now();
            assert!(pressed.repaint && pressed.actions.is_empty() && pressed.requests.is_empty());
            without_list.handle_input_bytes(b"\x02");
            let due = state.key_hints_deadline.expect("list is scheduled");
            assert!(due >= before + DELAY && due <= after + DELAY);

            let now = due - DELAY + Duration::from_millis(ms);
            assert_eq!(state.tick_key_hints(now), shown, "{ms} ms");
            assert_eq!(drawn(&mut state, 80, 24).is_some(), shown, "{ms} ms");

            let outcome = state.handle_input_bytes(key.as_bytes());
            let expected = without_list.handle_input_bytes(key.as_bytes());
            assert_eq!(
                format!("{:?} {:?}", outcome.actions, outcome.requests),
                format!("{:?} {:?}", expected.actions, expected.requests),
                "{key:?} after {ms} ms"
            );
            assert!(outcome.repaint, "{key:?} after {ms} ms");
            assert_eq!(state.mode, without_list.mode, "{key:?} after {ms} ms");
            assert_eq!(state.overlay.is_some(), key == "?");
            let sent = (outcome.actions.len(), outcome.requests.len());
            let once = match key {
                "=" | "v" => (1, 0),
                "\x02" => (0, 1),
                _ => (0, 0),
            };
            assert_eq!(sent, once, "{key:?} after {ms} ms");

            assert!(!state.tick_key_hints(due + DELAY));
            assert_eq!(drawn(&mut state, 80, 24), None, "{key:?} after {ms} ms");
        }
    }
}

#[test]
fn a_second_prefix_starts_a_new_wait() {
    let mut state = client("");
    state.handle_input_bytes(b"\x02");
    // The first press was half a second ago, so its list is due in 0.1 seconds.
    let first = state.key_hints_deadline.unwrap() - Duration::from_millis(500);
    state.key_hints_deadline = Some(first);
    state.handle_input_bytes(b"\x1b");
    state.handle_input_bytes(b"\x02");
    let second = state.key_hints_deadline.unwrap();
    assert!(!state.tick_key_hints(first));
    assert!(!state.tick_key_hints(second - Duration::from_millis(1)));
    assert_eq!(drawn(&mut state, 80, 24), None);
    assert!(state.tick_key_hints(second));
    assert!(drawn(&mut state, 80, 24).is_some());

    // A list that was already shown waits again as well.
    state.handle_input_bytes(b"\x1b");
    state.handle_input_bytes(b"\x02");
    assert_eq!(drawn(&mut state, 80, 24), None);
}

#[test]
fn ten_idle_minutes_repaint_at_most_once() {
    for (toml, prefix, repaints) in [
        ("", false, 0),
        ("", true, 1),
        ("[ui]\nkey_hints = false", true, 0),
    ] {
        let mut state = client(toml);
        if prefix {
            state.handle_input_bytes(b"\x02");
        }
        let start = Instant::now();
        let painted = (0..6000)
            .filter(|tick| state.tick_key_hints(start + Duration::from_millis(100 * tick)))
            .count();
        assert_eq!(painted, repaints, "{toml:?} prefix={prefix}");
    }
}

#[test]
fn the_list_has_the_most_used_keys_first_and_names_the_rest_when_cut() {
    let all = listed("", 200, 60);
    assert_eq!(all.len(), 37);
    assert_eq!(
        all[..20],
        [
            "v split vertical",
            "- split horizontal",
            "c new tab",
            "n next tab",
            "p previous tab",
            "1..9 switch tab 1-9",
            "x close pane",
            "z zoom pane",
            "h focus pane left",
            "j focus pane down",
            "k focus pane up",
            "l focus pane right",
            "w workspace navigation",
            "g session navigator",
            "[ copy mode",
            "r resize mode",
            "= equalize panes",
            "q detach",
            "shift+n new workspace",
            "b toggle sidebar",
        ]
    );
    for entry in [
        "? keybinds",
        "shift+h swap pane left",
        "shift+l swap pane right",
    ] {
        assert!(all.iter().any(|listed| listed == entry), "{entry}");
    }

    let others = all
        .iter()
        .filter(|entry| *entry != "? keybinds")
        .cloned()
        .collect::<Vec<_>>();
    for (width, height, capacity) in [(38, 5, 1), (54, 22, 12), (74, 15, 16), (200, 21, 36)] {
        let mut expected = others[..capacity - 1].to_vec();
        expected.push("? all keys".into());
        assert_eq!(listed("", width, height), expected, "{width}x{height}");
        // Without a help key there is nothing to point to.
        assert_eq!(
            listed("[keys]\nhelp = \"\"", width, height),
            others[..capacity],
            "{width}x{height} without a help key"
        );
    }
    // 39 places are enough for 37 keys.
    assert_eq!(listed("", 200, 23), all);
}

#[test]
fn the_list_follows_own_removed_and_repeated_keys() {
    let entries = listed(
        r#"
[keys]
prefix = "ctrl+a"
new_tab = ["prefix+c", "prefix+t", "ctrl+t"]
equalize_panes = "prefix+f"
zoom = "ctrl+g"
close_pane = ""
"#,
        200,
        60,
    );
    // Two keys fewer than the default list, and direct keys are not listed.
    assert_eq!(entries.len(), 35);
    for entry in ["c / t new tab", "f equalize panes"] {
        assert!(entries.iter().any(|listed| listed == entry), "{entry}");
    }
    for gone in ["= ", "zoom pane", "close pane", "ctrl+"] {
        assert!(
            !entries.iter().any(|listed| listed.contains(gone)),
            "{gone}"
        );
    }
}

#[test]
fn no_prefix_keys_draw_no_empty_box() {
    let mut toml = String::from("[keys]\n");
    for action in [
        "help",
        "settings",
        "new_workspace",
        "new_worktree",
        "rename_workspace",
        "close_workspace",
        "workspace_picker",
        "goto",
        "detach",
        "reload_config",
        "open_notification_target",
        "new_tab",
        "rename_tab",
        "previous_tab",
        "next_tab",
        "switch_tab",
        "close_tab",
        "rename_pane",
        "edit_scrollback",
        "copy_mode",
        "focus_pane_left",
        "focus_pane_down",
        "focus_pane_up",
        "focus_pane_right",
        "swap_pane_left",
        "swap_pane_down",
        "swap_pane_up",
        "swap_pane_right",
        "cycle_pane_next",
        "cycle_pane_previous",
        "split_vertical",
        "split_horizontal",
        "close_pane",
        "zoom",
        "resize_mode",
        "equalize_panes",
        "toggle_sidebar",
    ] {
        toml.push_str(&format!("{action} = \"\"\n"));
    }
    assert!(listed(&toml, 200, 60).is_empty());
    let mut state = client(&toml);
    show_hints(&mut state);
    assert_eq!(drawn(&mut state, 200, 60), None);
}

#[test]
fn the_list_stays_in_its_corner_at_every_size() {
    let config = client("").config;
    for width in [0, 1, 2, 3, 37, 38, 39, 73, 74, 75, 109, 110, 111, 200] {
        for height in [0, 1, 2, 3, 4, 5, 6, 7, 9, 10, 20, 40, 41, 60] {
            let area = Rect::new(3, 2, width, height);
            let mut buffer = Buffer::filled(
                Rect::new(0, 0, width + 6, height + 6),
                ratatui::buffer::Cell::new("x"),
            );
            let rect =
                render::render_key_hints(&mut buffer, area, &config.keybinds, &config.palette);
            assert_eq!(
                rect.is_some(),
                width >= COLUMN + 2 && height >= 5,
                "{width}x{height}"
            );
            let rect = rect.unwrap_or_default();
            if !rect.is_empty() {
                assert!(rect.x >= area.x && rect.y >= area.y, "{width}x{height}");
                assert_eq!(
                    (rect.right(), rect.bottom()),
                    (area.right(), area.bottom()),
                    "{width}x{height}"
                );
                assert!(rect.height * 3 <= height * 2, "{width}x{height}");
            }
            for position in buffer.area.positions() {
                assert!(
                    rect.contains(position) || buffer[position].symbol() == "x",
                    "{width}x{height} drew at {position:?}"
                );
            }
        }
    }
}

#[test]
fn a_shown_list_follows_a_resize_and_leaves_the_mode_bar_free() {
    for toml in ["", "[ui]\ntab_bar_position = \"bottom\""] {
        let mut state = client(toml);
        show_hints(&mut state);
        for (cols, rows, fits) in [
            (200, 60, true),
            (80, 24, true),
            (40, 10, true),
            (20, 5, false),
            (80, 24, true),
        ] {
            let list = drawn(&mut state, cols, rows);
            assert_eq!(list.is_some(), fits, "{cols}x{rows} {toml:?}");
            let Some(list) = list else { continue };
            let layout = state.layout(cols, rows);
            let pane = layout.pane_surface;
            // The mode bar takes the last row, or the tab row when that is below.
            let bottom = if layout.tab_bar.y > pane.y {
                pane.bottom()
            } else {
                pane.bottom() - 1
            };
            assert!(
                list.x >= pane.x && list.y >= pane.y,
                "{cols}x{rows} {toml:?}"
            );
            assert_eq!(
                (list.right(), list.bottom()),
                (pane.right(), bottom),
                "{cols}x{rows} {toml:?}"
            );
            let frame = state.compose(cols, rows).unwrap();
            assert!(
                frame_rows(&frame)[usize::from(bottom)].contains(" PREFIX "),
                "{cols}x{rows} {toml:?}"
            );
        }
    }
}

#[test]
fn popups_help_and_copy_mode_get_no_list_on_top() {
    let mut state = client("");
    show_hints(&mut state);
    assert!(drawn(&mut state, 80, 24).is_some());
    state.overlay = Some(ClientShellOverlay::Help(ClientHelpOverlay {
        query: TextEditor::default(),
        search_focused: false,
        scroll: 0,
    }));
    assert_eq!(drawn(&mut state, 80, 24), None);
    state.overlay = None;
    assert!(drawn(&mut state, 80, 24).is_some());
    state.set_pane_surface(surface_with_popup());
    assert_eq!(drawn(&mut state, 80, 24), None);

    let mut state = client("");
    let mut pane_surface = surface();
    pane_surface.panes[0].scroll = Some(crate::protocol::PaneSurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: 20,
        viewport_rows: 2,
    });
    state.set_pane_surface(pane_surface);
    state.compose(80, 24).unwrap();
    state.record_binding(
        crate::input::KeybindMatch::Action(crate::input::KeybindAction::CopyMode),
        &mut ClientShellInput::default(),
    );
    assert_eq!(state.mode, ClientShellMode::Copy);
    state.handle_input_bytes(b"\x02");
    assert_eq!(state.mode, ClientShellMode::Prefix);
    assert!(!state.tick_key_hints(Instant::now() + DELAY));
    assert_eq!(drawn(&mut state, 80, 24), None);
}

#[test]
fn the_cursor_and_text_below_the_list_come_back() {
    let mut state = client("");
    show_hints(&mut state);
    let list = drawn(&mut state, 80, 24).unwrap();
    let pane = state.layout(80, 24).pane_surface;
    for (x, y) in [
        (list.x, list.y),
        (list.right() - 1, list.bottom() - 1),
        (list.x - 1, list.y),
        (list.x, list.y - 1),
    ] {
        let mut pane_surface = surface();
        pane_surface.frame = FrameData::from_ratatui_buffer_with_hyperlinks(
            &Buffer::filled(
                Rect::new(0, 0, pane.width, pane.height),
                ratatui::buffer::Cell::new("x"),
            ),
            Some(crate::protocol::CursorState {
                x: x - pane.x,
                y: y - pane.y,
                visible: true,
                shape: 2,
            }),
            &[],
        );
        state.set_pane_surface(pane_surface);
        state.key_hints_visible = true;
        let below = list.contains((x, y).into());
        let shown = state.compose(80, 24).unwrap();
        assert_eq!(shown.cursor.is_none(), below, "{x},{y}");
        let cell = usize::from(y) * 80 + usize::from(x);
        assert_eq!(shown.cells[cell].symbol != "x", below, "{x},{y}");

        state.key_hints_visible = false;
        let after = state.compose(80, 24).unwrap();
        let cursor = after.cursor.as_ref().expect("cursor is back");
        assert_eq!((cursor.x, cursor.y), (x, y));
        assert_eq!(after.cells[cell].symbol, "x");
    }
}

#[test]
fn a_reload_that_turns_the_list_off_keeps_it_off() {
    let on = Config::default();
    let off: Config = toml::from_str("[ui]\nkey_hints = false").unwrap();
    assert!(on.ui.key_hints && !off.ui.key_hints);
    for shown in [false, true] {
        let mut state = client("");
        state.handle_input_bytes(b"\x02");
        let due = state.key_hints_deadline.unwrap();
        if shown {
            assert!(state.tick_key_hints(due));
            assert!(drawn(&mut state, 80, 24).is_some());
        }
        state.config.apply_live_config(&off, &[], &[]);
        assert_eq!(drawn(&mut state, 80, 24), None);
        state.tick_key_hints(due + DELAY);
        assert_eq!(drawn(&mut state, 80, 24), None, "shown={shown}");

        state.handle_input_bytes(b"\x1b");
        state.handle_input_bytes(b"\x02");
        assert_eq!(state.key_hints_deadline, None);
        assert!(!state.tick_key_hints(Instant::now() + DELAY));
        assert_eq!(drawn(&mut state, 80, 24), None);

        state.handle_input_bytes(b"\x1b");
        state.config.apply_live_config(&on, &[], &[]);
        show_hints(&mut state);
        assert!(drawn(&mut state, 80, 24).is_some());
    }
}

#[test]
fn wide_letters_and_long_keys_keep_the_columns_straight() {
    // The server sends custom commands; their keys replace the local ones.
    let mut projection = snapshot();
    for (keys, description) in [
        (
            vec!["prefix+shift+f1", "prefix+shift+f2", "prefix+shift+f3"],
            "ウィンドウを全部閉じる長い説明です",
        ),
        (vec!["prefix+u"], "a打开一个新的窗口并且运行所有的测试"),
    ] {
        projection
            .commands
            .push(crate::protocol::ClientShellCommand {
                command_id: description.into(),
                binding_label: keys.join(" / "),
                binding_labels: keys.into_iter().map(Into::into).collect(),
                action: crate::protocol::ClientShellCommandAction::Shell,
                description: Some(description.into()),
            });
    }
    let mut state = client("");
    state.set_snapshot(Box::new(projection));
    let config = state.config;
    assert_eq!(config.keybinds.keybinds.custom_commands.len(), 2);
    // Both columns are at their widest: 12 for the key, 24 for the label.
    const WIDE_COLUMN: u16 = 12 + 24 + 3;
    let area = Rect::new(0, 0, 200, 60);
    let mut buffer = Buffer::empty(area);
    let rect = render::render_key_hints(&mut buffer, area, &config.keybinds, &config.palette)
        .expect("list");
    assert_eq!(rect.width, 3 * WIDE_COLUMN + 2);
    let mut text = String::new();
    for y in rect.y + 1..rect.bottom() - 1 {
        // Step over the second half of each wide letter, as a terminal does.
        let mut stops = Vec::new();
        let mut x = rect.x;
        while x < rect.right() {
            stops.push(x);
            text.push_str(buffer[(x, y)].symbol());
            x += (buffer[(x, y)].symbol().width() as u16).max(1);
        }
        assert_eq!(x, rect.right(), "row {y}");
        assert_eq!(buffer[(rect.x, y)].symbol(), "│");
        assert_eq!(buffer[(rect.right() - 1, y)].symbol(), "│");
        assert!(stops.contains(&(rect.right() - 1)), "row {y}");
        for column in 0..3 {
            let start = rect.x + 1 + column * WIDE_COLUMN;
            for gap in [start, start + 13, start + WIDE_COLUMN - 1] {
                assert!(stops.contains(&gap), "row {y}");
                assert_eq!(buffer[(gap, y)].symbol(), " ", "row {y}");
            }
        }
    }
    assert!(text.contains(" shift+f1 / s ウィンドウを全部閉じる長 "));
    assert!(text.contains(" u            a打开一个新的窗口并且运  "));
}

#[test]
fn the_list_is_readable_in_every_theme_with_known_colours() {
    let config = client("").config;
    let area = Rect::new(0, 0, 54, 22);
    for name in crate::config::THEME_NAMES
        .iter()
        .filter(|name| **name != "terminal")
    {
        let palette = Palette::from_name(name).unwrap();
        let mut buffer = Buffer::empty(area);
        let rect = render::render_key_hints(&mut buffer, area, &config.keybinds, &palette).unwrap();
        for x in [rect.x + 2, rect.x + 3 + KEY_WIDTH] {
            let cell = &buffer[(x, rect.y + 1)];
            assert_ne!(cell.symbol(), " ", "{name}");
            let [text, background] = [cell.fg, cell.bg].map(|color| match color {
                ratatui::style::Color::Rgb(r, g, b) => RgbColor { r, g, b },
                other => panic!("{name}: expected RGB, got {other:?}"),
            });
            let contrast = text.contrast_ratio(background);
            assert!(contrast >= 3.0, "{name}: {contrast:.2}:1");
        }
    }
}

#[test]
fn only_the_window_with_the_prefix_shows_the_list() {
    let mut pressed = client("");
    let mut other = client("");
    show_hints(&mut pressed);
    assert!(drawn(&mut pressed, 80, 24).is_some());
    assert!(!other.tick_key_hints(Instant::now() + DELAY));
    assert_eq!(drawn(&mut other, 80, 24), None);
}

#[test]
fn a_click_on_the_list_reaches_the_pane_below() {
    let [with_list, without_list] = [true, false].map(|shown| {
        let mut state = client("");
        state.config.mouse_capture = false;
        let pane = state.layout(80, 24).pane_surface;
        let mut pane_surface = surface();
        let target = &mut pane_surface.panes[0];
        for rect in [&mut target.rect, &mut target.inner_rect] {
            rect.width = pane.width;
            rect.height = pane.height;
        }
        target.mouse_reporting = true;
        state.set_pane_surface(pane_surface);
        show_hints(&mut state);
        let point = (pane.right() - 2, pane.bottom() - 3);
        let list = drawn(&mut state, 80, 24).expect("list");
        assert!(list.contains(point.into()));
        state.key_hints_visible = shown;
        state.compose(80, 24).unwrap();
        let click = [MouseEventKind::Down, MouseEventKind::Up].map(|kind| {
            RawInputEvent::Mouse(MouseEvent {
                kind: kind(MouseButton::Left),
                column: point.0,
                row: point.1,
                modifiers: KeyModifiers::empty(),
            })
        });
        let outcome = state.handle_raw_events(click.into());
        assert!(!outcome.requests.is_empty());
        format!(
            "{:?} {:?} {:?}",
            outcome.actions, outcome.requests, state.mode
        )
    });
    assert_eq!(with_list, without_list);
}
