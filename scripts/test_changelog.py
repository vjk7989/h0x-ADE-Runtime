from __future__ import annotations

import hashlib
import json
import re
import tempfile
import unittest
from pathlib import Path

from scripts.changelog import (
    ChangelogError,
    archived_releases_from_current_manifest,
    build_latest_json,
    build_parser,
    canonicalize_manifest,
    DEFAULT_LIVE_MANIFEST_URL,
    DEFAULT_PRODUCT_ANNOUNCEMENT_PATH,
    default_release_assets,
    ensure_current_release_assets_are_mirrored,
    ensure_manifest_is_outdated,
    ensure_manifest_matches_expected,
    extract_section_body,
    infer_protocol_from_notes,
    load_product_announcement,
    manifest_from_release_payload,
    prepare_release,
    read_endpoint_protocol_generation,
    read_protocol_version,
    release_latest_json,
)


def release_assets(version: str) -> dict[str, str]:
    normalized = version.removeprefix("v")
    return {
        **default_release_assets(normalized),
        "windows-x86_64": f"https://github.com/hyper-0x/h0x-ADE-Runtime-Releases/releases/download/v{normalized}/h0x-windows-x86_64.zip",
    }


def release_sha256() -> dict[str, str]:
    return {
        "linux-x86_64": "a" * 64,
        "linux-aarch64": "b" * 64,
        "macos-x86_64": "c" * 64,
        "macos-aarch64": "d" * 64,
        "windows-x86_64": "e" * 64,
    }


def release_assets_with_digests() -> list[dict[str, str]]:
    return [
        {
            "name": (
                "h0x-windows-x86_64.zip"
                if target == "windows-x86_64"
                else f"h0x-{target}"
            ),
            "url": f"https://example.com/{target}{'.zip' if target == 'windows-x86_64' else ''}",
            "digest": f"sha256:{digest * 64}",
        }
        for target, digest in (
            ("linux-x86_64", "a"),
            ("linux-aarch64", "b"),
            ("macos-x86_64", "c"),
            ("macos-aarch64", "d"),
            ("windows-x86_64", "e"),
        )
    ]


class ChangelogScriptTests(unittest.TestCase):
    def test_prepare_release_moves_unreleased_into_versioned_section(self) -> None:
        original = """# Changelog\n\n## Unreleased\n\n### Fixed\n- Smoothed Claude flapping.\n\n## [0.1.0] - 2026-03-27\n\n### Added\n- Initial release.\n"""

        updated = prepare_release(original, "0.1.1", "2026-03-28")

        self.assertIn("## Unreleased\n\n## [0.1.1] - 2026-03-28", updated)
        self.assertIn("### Fixed\n- Smoothed Claude flapping.", updated)
        self.assertIn("## [0.1.0] - 2026-03-27", updated)

    def test_prepare_release_accepts_bracketed_unreleased_heading(self) -> None:
        original = """# Changelog\n\n## [Unreleased]\n\n### Added\n- Added sounds.\n"""

        updated = prepare_release(original, "0.1.1", "2026-03-28")

        self.assertIn("## Unreleased\n\n## [0.1.1] - 2026-03-28", updated)
        self.assertIn("### Added\n- Added sounds.", updated)

    def test_extract_section_body_returns_requested_version_only(self) -> None:
        changelog = """# Changelog\n\n## Unreleased\n\n## [0.1.1] - 2026-03-28\n\n### Fixed\n- Smoothed Claude flapping.\n\n## [0.1.0] - 2026-03-27\n\n### Added\n- Initial release.\n"""

        body = extract_section_body(changelog, "0.1.1")

        self.assertEqual(body, "### Fixed\n- Smoothed Claude flapping.\n")

    def test_build_latest_json_trims_notes(self) -> None:
        manifest = json.loads(
            build_latest_json(
                "0.1.1",
                "\n### Fixed\n- One\n\n",
                release_assets("0.1.1"),
                release_sha256(),
            )
        )

        self.assertEqual(manifest["protocol"], read_protocol_version())
        self.assertEqual(manifest["notes"], "### Fixed\n- One")

    def test_build_latest_json_uses_selected_release_endpoint_generation(self) -> None:
        manifest = json.loads(build_latest_json(
            "0.1.1", "Release notes", release_assets("0.1.1"), release_sha256(),
            endpoint_generation=7,
        ))
        self.assertEqual(manifest["endpoint_generation"], 7)
        self.assertEqual(manifest["releases"]["0.1.1"]["endpoint_generation"], 7)

    def test_build_latest_json_embeds_notes_and_release_assets(self) -> None:
        manifest = json.loads(
            build_latest_json(
                "v0.1.1",
                "### Fixed\n- Smoothed Claude flapping.\n",
                release_assets("0.1.1"),
                release_sha256(),
            )
        )

        self.assertEqual(manifest["version"], "0.1.1")
        self.assertEqual(manifest["protocol"], read_protocol_version())
        self.assertEqual(manifest["notes"], "### Fixed\n- Smoothed Claude flapping.")
        self.assertEqual(
            manifest["assets"],
            {
                "linux-x86_64": "https://github.com/hyper-0x/h0x-ADE-Runtime-Releases/releases/download/v0.1.1/h0x-linux-x86_64",
                "linux-aarch64": "https://github.com/hyper-0x/h0x-ADE-Runtime-Releases/releases/download/v0.1.1/h0x-linux-aarch64",
                "macos-x86_64": "https://github.com/hyper-0x/h0x-ADE-Runtime-Releases/releases/download/v0.1.1/h0x-macos-x86_64",
                "macos-aarch64": "https://github.com/hyper-0x/h0x-ADE-Runtime-Releases/releases/download/v0.1.1/h0x-macos-aarch64",
                "windows-x86_64": "https://github.com/hyper-0x/h0x-ADE-Runtime-Releases/releases/download/v0.1.1/h0x-windows-x86_64.zip",
            },
        )
        self.assertEqual(manifest["releases"]["0.1.1"]["assets"], manifest["assets"])
        self.assertEqual(manifest["sha256"], release_sha256())
        self.assertEqual(manifest["releases"]["0.1.1"]["sha256"], manifest["sha256"])

    def test_build_latest_json_embeds_product_announcement(self) -> None:
        manifest = json.loads(
            build_latest_json(
                "0.1.1",
                "### Fixed\n- One",
                release_assets("0.1.1"),
                release_sha256(),
                announcement={"id": "keybinding-v2", "title": "Keybind Refactor", "body": "body"},
            )
        )

        self.assertEqual(
            manifest["announcement"],
            {"id": "keybinding-v2", "title": "Keybind Refactor", "body": "body"},
        )
        self.assertEqual(
            manifest["releases"]["0.1.1"]["announcement"],
            {"id": "keybinding-v2", "title": "Keybind Refactor", "body": "body"},
        )

    def test_build_latest_json_preserves_previous_release_metadata(self) -> None:
        manifest = json.loads(
            build_latest_json(
                "0.1.2",
                "### Fixed\n- Two",
                release_assets("0.1.2"),
                release_sha256(),
                releases={"0.1.1": {"notes": "### Fixed\n- One"}},
            )
        )

        self.assertEqual(list(manifest["releases"]), ["0.1.2", "0.1.1"])
        self.assertEqual(manifest["releases"]["0.1.2"]["notes"], "### Fixed\n- Two")
        self.assertEqual(manifest["releases"]["0.1.2"]["protocol"], read_protocol_version())
        self.assertEqual(manifest["releases"]["0.1.2"]["assets"], release_assets("0.1.2"))
        self.assertEqual(manifest["releases"]["0.1.1"]["notes"], "### Fixed\n- One")
        self.assertEqual(manifest["releases"]["0.1.1"]["assets"], default_release_assets("0.1.1"))

    def test_build_latest_json_accepts_release_metadata_assets(self) -> None:
        assets = default_release_assets("0.1.1")
        manifest = json.loads(
            build_latest_json(
                "0.1.2",
                "### Fixed\n- Two",
                release_assets("0.1.2"),
                release_sha256(),
                releases={"0.1.1": {"notes": "### Fixed\n- One", "assets": assets}},
            )
        )

        self.assertEqual(manifest["releases"]["0.1.1"]["assets"], assets)

    def test_build_latest_json_preserves_release_metadata_protocol(self) -> None:
        manifest = json.loads(
            build_latest_json(
                "0.1.2",
                "### Fixed\n- Two",
                release_assets("0.1.2"),
                release_sha256(),
                releases={"0.1.1": {"notes": "### Fixed\n- One", "protocol": 7}},
            )
        )

        self.assertEqual(manifest["releases"]["0.1.1"]["protocol"], 7)

    def test_build_latest_json_infers_release_metadata_protocol_from_notes(self) -> None:
        manifest = json.loads(
            build_latest_json(
                "0.1.2",
                "### Fixed\n- Two",
                release_assets("0.1.2"),
                release_sha256(),
                releases={
                    "0.1.1": {
                        "notes": "### Breaking Changes\n- The client/server protocol is now version 7."
                    }
                },
            )
        )

        self.assertEqual(manifest["releases"]["0.1.1"]["protocol"], 7)

    def test_archived_releases_from_current_manifest_seeds_legacy_root(self) -> None:
        releases = archived_releases_from_current_manifest(
            {
                "version": "0.1.1",
                "protocol": 3,
                "notes": "### Fixed\n- One",
                "announcement": {
                    "id": "one",
                    "title": "One",
                    "body": "body",
                },
            }
        )

        self.assertEqual(
            releases,
            {
                "0.1.1": {
                    "notes": "### Fixed\n- One",
                    "protocol": 3,
                    "assets": default_release_assets("0.1.1"),
                    "announcement": {
                        "id": "one",
                        "title": "One",
                        "body": "body",
                    },
                }
            },
        )

    def test_archived_releases_from_current_manifest_prefers_root_for_current_version(self) -> None:
        releases = archived_releases_from_current_manifest(
            {
                "version": "0.1.2",
                "protocol": read_protocol_version(),
                "notes": "### Fixed\n- Root",
                "releases": {
                    "0.1.2": {"notes": "### Fixed\n- Stale"},
                    "0.1.1": {"notes": "### Fixed\n- One"},
                },
            }
        )

        self.assertEqual(releases["0.1.2"]["notes"], "### Fixed\n- Root")
        self.assertEqual(releases["0.1.1"]["notes"], "### Fixed\n- One")
        self.assertEqual(releases["0.1.2"]["protocol"], read_protocol_version())
        self.assertEqual(releases["0.1.2"]["assets"], default_release_assets("0.1.2"))
        self.assertEqual(releases["0.1.1"]["assets"], default_release_assets("0.1.1"))

    def test_infer_protocol_from_notes(self) -> None:
        self.assertEqual(
            infer_protocol_from_notes("The client/server protocol is now version 10."),
            10,
        )
        self.assertEqual(
            infer_protocol_from_notes("The client/server protocol version 9."),
            9,
        )
        self.assertIsNone(infer_protocol_from_notes("No wire changes."))

    def write_temp_json(self, content: str) -> Path:
        tmp = tempfile.NamedTemporaryFile("w", delete=False, encoding="utf-8")
        with tmp:
            tmp.write(content)
        return Path(tmp.name)

    def test_checked_in_product_announcement_is_valid_or_null(self) -> None:
        self.assertTrue(DEFAULT_PRODUCT_ANNOUNCEMENT_PATH.is_file())
        load_product_announcement(DEFAULT_PRODUCT_ANNOUNCEMENT_PATH)

    def test_load_product_announcement_accepts_null(self) -> None:
        path = self.write_temp_json("null\n")
        try:
            self.assertIsNone(load_product_announcement(path))
        finally:
            path.unlink(missing_ok=True)

    def test_load_product_announcement_accepts_valid_object(self) -> None:
        path = self.write_temp_json(
            json.dumps({"id": "keybinding-v2", "title": "Keybind Refactor", "body": "Body"})
        )
        try:
            self.assertEqual(
                load_product_announcement(path),
                {"id": "keybinding-v2", "title": "Keybind Refactor", "body": "Body"},
            )
        finally:
            path.unlink(missing_ok=True)

    def test_load_product_announcement_rejects_missing_file(self) -> None:
        path = Path(tempfile.gettempdir()) / "h0x-missing-product-announcement.json"
        path.unlink(missing_ok=True)
        with self.assertRaisesRegex(ChangelogError, "file not found"):
            load_product_announcement(path)

    def test_load_product_announcement_rejects_missing_empty_or_extra_fields(self) -> None:
        cases = [
            ({"id": "keybinding-v2", "title": "Keybind Refactor"}, "body"),
            ({"id": "", "title": "Keybind Refactor", "body": "Body"}, "id"),
            ({"id": "keybinding-v2", "title": "Keybind Refactor", "body": "Body", "cta": "x"}, "unsupported"),
        ]
        for payload, expected in cases:
            path = self.write_temp_json(json.dumps(payload))
            try:
                with self.assertRaisesRegex(ChangelogError, expected):
                    load_product_announcement(path)
            finally:
                path.unlink(missing_ok=True)

    def test_load_product_announcement_rejects_invalid_id(self) -> None:
        path = self.write_temp_json(
            json.dumps({"id": "Keybinding V2", "title": "Keybind Refactor", "body": "Body"})
        )
        try:
            with self.assertRaisesRegex(ChangelogError, "invalid id"):
                load_product_announcement(path)
        finally:
            path.unlink(missing_ok=True)

    def test_manifest_from_release_payload_uses_release_body_and_asset_digests(self) -> None:
        manifest = manifest_from_release_payload(
            {
                "tagName": "v0.1.1",
                "isDraft": False,
                "isPrerelease": False,
                "body": "### Fixed\n- One\n",
                "assets": release_assets_with_digests(),
            },
            "0.1.1",
        )

        self.assertEqual(
            manifest,
            {
                "version": "0.1.1",
                "protocol": read_protocol_version(),
                "endpoint_generation": read_endpoint_protocol_generation(),
                "notes": "### Fixed\n- One",
                "assets": {
                    "linux-x86_64": "https://example.com/linux-x86_64",
                    "linux-aarch64": "https://example.com/linux-aarch64",
                    "macos-x86_64": "https://example.com/macos-x86_64",
                    "macos-aarch64": "https://example.com/macos-aarch64",
                    "windows-x86_64": "https://example.com/windows-x86_64.zip",
                },
                "sha256": release_sha256(),
            },
        )

    def test_manifest_from_release_payload_uses_explicit_compatibility_versions(self) -> None:
        args = build_parser().parse_args([
            "verify-release-state", "--version", "0.1.1",
            "--protocol", "42", "--endpoint-generation", "7",
        ])
        manifest = manifest_from_release_payload(
            {
                "tagName": "v0.1.1",
                "isDraft": False,
                "isPrerelease": False,
                "body": "### Fixed\n- One\n",
                "assets": release_assets_with_digests(),
            },
            "0.1.1",
            protocol=args.protocol,
            endpoint_generation=args.endpoint_generation,
        )

        self.assertEqual(manifest["protocol"], 42)
        self.assertEqual(manifest["endpoint_generation"], 7)

    def test_manifest_from_release_payload_rejects_missing_digest(self) -> None:
        assets = release_assets_with_digests()
        assets[0].pop("digest")

        with self.assertRaisesRegex(ChangelogError, "missing a SHA-256 digest"):
            manifest_from_release_payload(
                {
                    "tagName": "v0.1.1",
                    "isDraft": False,
                    "isPrerelease": False,
                    "body": "### Fixed\n- One\n",
                    "assets": assets,
                },
                "0.1.1",
            )

    def test_manifest_from_release_payload_rejects_missing_asset(self) -> None:
        with self.assertRaisesRegex(ChangelogError, "missing asset h0x-macos-aarch64"):
            manifest_from_release_payload(
                {
                    "tagName": "v0.1.1",
                    "isDraft": False,
                    "isPrerelease": False,
                    "body": "### Fixed\n- One\n",
                    "assets": [
                        {"name": "h0x-linux-x86_64", "url": "https://example.com/linux-x86_64"},
                        {"name": "h0x-linux-aarch64", "url": "https://example.com/linux-aarch64"},
                        {"name": "h0x-macos-x86_64", "url": "https://example.com/macos-x86_64"},
                    ],
                },
                "0.1.1",
            )

    def test_ensure_manifest_is_outdated_rejects_same_or_newer_version(self) -> None:
        with self.assertRaisesRegex(ChangelogError, "already at v0.1.1"):
            ensure_manifest_is_outdated({"version": "0.1.1"}, "0.1.1")

        with self.assertRaisesRegex(ChangelogError, "already at v0.1.2"):
            ensure_manifest_is_outdated({"version": "0.1.2"}, "0.1.1")

    def test_ensure_manifest_is_outdated_allows_older_version(self) -> None:
        ensure_manifest_is_outdated({"version": "0.1.0"}, "0.1.1")

    def release_template(self, version: str = "0.1.0") -> dict:
        return json.loads(
            build_latest_json(
                version,
                "### New\n- First",
                release_assets(version),
                sha256={target: "0" * 64 for target in release_sha256()},
                releases={"0.0.9": {"notes": "### Fixed\n- Old", "assets": default_release_assets("0.0.9")}},
            )
        )

    def test_release_latest_json_builds_the_tag_version_from_an_older_template(self) -> None:
        manifest = json.loads(
            release_latest_json(
                self.release_template(),
                "v0.1.1",
                "### Fixed\n- One\n",
                release_sha256(),
                "hyper-0x/h0x-ADE-Runtime-Releases",
            )
        )

        self.assertEqual(manifest["version"], "0.1.1")
        self.assertEqual(manifest["notes"], "### Fixed\n- One")
        self.assertEqual(manifest["assets"], release_assets("0.1.1"))
        self.assertEqual(manifest["sha256"], release_sha256())
        self.assertEqual(manifest["protocol"], read_protocol_version())
        self.assertEqual(manifest["endpoint_generation"], read_endpoint_protocol_generation())
        self.assertEqual(list(manifest["releases"]), ["0.1.1", "0.1.0", "0.0.9"])
        current = manifest["releases"]["0.1.1"]
        self.assertEqual(current["notes"], "### Fixed\n- One")
        self.assertEqual(current["assets"], release_assets("0.1.1"))
        self.assertEqual(current["sha256"], release_sha256())
        self.assertEqual(manifest["releases"]["0.1.0"]["notes"], "### New\n- First")
        self.assertEqual(manifest["releases"]["0.1.0"]["assets"], release_assets("0.1.0"))
        self.assertEqual(manifest["releases"]["0.0.9"]["notes"], "### Fixed\n- Old")
        self.assertNotIn("note", manifest)

    def test_release_latest_json_uses_the_given_repository(self) -> None:
        manifest = json.loads(
            release_latest_json(self.release_template(), "0.1.1", "notes", release_sha256(), "someone/fork")
        )

        self.assertEqual(
            manifest["assets"]["windows-x86_64"],
            "https://github.com/someone/fork/releases/download/v0.1.1/h0x-windows-x86_64.zip",
        )

    def test_release_latest_json_rejects_a_template_at_the_same_or_a_newer_version(self) -> None:
        for template_version in ("0.1.1", "0.2.0"):
            with self.assertRaisesRegex(ChangelogError, f"already at v{template_version}"):
                release_latest_json(
                    self.release_template(template_version),
                    "0.1.1",
                    "notes",
                    release_sha256(),
                    "hyper-0x/h0x-ADE-Runtime-Releases",
                )

    def test_release_latest_json_rejects_empty_notes_and_missing_digests(self) -> None:
        with self.assertRaisesRegex(ChangelogError, "release notes are empty"):
            release_latest_json(self.release_template(), "0.1.1", " \n", release_sha256(), "o/r")

        digests = release_sha256()
        del digests["windows-x86_64"]
        with self.assertRaises(ChangelogError):
            release_latest_json(self.release_template(), "0.1.1", "notes", digests, "o/r")

    def test_release_latest_json_command_hashes_the_downloaded_artifacts(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            template = root / "latest.json"
            template.write_text(json.dumps(self.release_template()), encoding="utf-8")
            notes = root / "RELEASE_NOTES.md"
            notes.write_text("### Fixed\n- One\n", encoding="utf-8")
            expected = {}
            for target, url in release_assets("0.1.1").items():
                name = url.rsplit("/", 1)[1]
                (root / name).mkdir()
                (root / name / name).write_bytes(target.encode())
                expected[target] = hashlib.sha256(target.encode()).hexdigest()
            output = root / "dist-latest.json"

            args = build_parser().parse_args([
                "release-latest-json", "--version", "0.1.1", "--repo", "hyper-0x/h0x-ADE-Runtime-Releases",
                "--notes", str(notes), "--artifacts", str(root), "--output", str(output),
                "--path", str(template),
            ])
            self.assertEqual(args.func(args), 0)

            manifest = json.loads(output.read_text(encoding="utf-8"))
            self.assertEqual(manifest["version"], "0.1.1")
            self.assertEqual(manifest["sha256"], expected)
            self.assertEqual(manifest["releases"]["0.1.1"]["sha256"], expected)

    def test_release_latest_json_command_fails_on_a_missing_artifact(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            template = root / "latest.json"
            template.write_text(json.dumps(self.release_template()), encoding="utf-8")
            notes = root / "RELEASE_NOTES.md"
            notes.write_text("notes", encoding="utf-8")
            args = build_parser().parse_args([
                "release-latest-json", "--version", "0.1.1", "--repo", "o/r",
                "--notes", str(notes), "--artifacts", str(root), "--output", str(root / "out.json"),
                "--path", str(template),
            ])
            with self.assertRaises(FileNotFoundError):
                args.func(args)
            self.assertFalse((root / "out.json").exists())

    def test_canonicalize_manifest_requires_all_asset_targets(self) -> None:
        with self.assertRaisesRegex(ChangelogError, "missing asset URL for macos-aarch64"):
            canonicalize_manifest(
                {
                    "version": "0.1.1",
                    "protocol": read_protocol_version(),
                    "notes": "### Fixed\n- One",
                    "assets": {
                        "linux-x86_64": "https://example.com/linux-x86_64",
                        "linux-aarch64": "https://example.com/linux-aarch64",
                        "macos-x86_64": "https://example.com/macos-x86_64",
                    },
                },
                "test manifest",
            )

    def test_ensure_manifest_matches_expected_normalizes_whitespace(self) -> None:
        actual = {
            "version": "v0.1.1",
            "protocol": read_protocol_version(),
            "endpoint_generation": read_endpoint_protocol_generation(),
            "notes": "\n### Fixed\n- One\n",
            "assets": {
                "linux-x86_64": " https://example.com/linux-x86_64 ",
                "linux-aarch64": "https://example.com/linux-aarch64",
                "macos-x86_64": "https://example.com/macos-x86_64",
                "macos-aarch64": "https://example.com/macos-aarch64",
                "windows-x86_64": "https://example.com/windows-x86_64.zip",
            },
            "sha256": release_sha256(),
        }
        expected = {
            "version": "0.1.1",
            "protocol": read_protocol_version(),
            "endpoint_generation": read_endpoint_protocol_generation(),
            "notes": "### Fixed\n- One",
            "assets": {
                "linux-x86_64": "https://example.com/linux-x86_64",
                "linux-aarch64": "https://example.com/linux-aarch64",
                "macos-x86_64": "https://example.com/macos-x86_64",
                "macos-aarch64": "https://example.com/macos-aarch64",
                "windows-x86_64": "https://example.com/windows-x86_64.zip",
            },
            "sha256": release_sha256(),
        }

        canonical = ensure_manifest_matches_expected(actual, expected, "test manifest")
        self.assertEqual(canonical, expected)

    def test_current_release_assets_must_be_mirrored(self) -> None:
        assets = release_assets("0.1.1")
        ensure_current_release_assets_are_mirrored(
            {
                "version": "0.1.1",
                "protocol": read_protocol_version(),
                "notes": "### Fixed\n- One",
                "assets": assets,
                "sha256": release_sha256(),
                "releases": {
                    "0.1.1": {
                        "notes": "### Fixed\n- One",
                        "assets": assets,
                        "sha256": release_sha256(),
                    }
                },
            },
            "test manifest",
        )

    def test_current_release_assets_must_match_top_level_assets(self) -> None:
        with self.assertRaisesRegex(ChangelogError, "assets must match top-level assets"):
            ensure_current_release_assets_are_mirrored(
                {
                    "version": "0.1.1",
                    "protocol": read_protocol_version(),
                    "notes": "### Fixed\n- One",
                    "assets": release_assets("0.1.1"),
                    "sha256": release_sha256(),
                    "releases": {
                        "0.1.1": {
                            "notes": "### Fixed\n- One",
                            "assets": release_assets("0.1.0"),
                            "sha256": release_sha256(),
                        }
                    },
                },
                "test manifest",
            )

    def test_ensure_manifest_matches_expected_rejects_different_notes(self) -> None:
        with self.assertRaisesRegex(ChangelogError, "does not match the published GitHub release manifest"):
            ensure_manifest_matches_expected(
                {
                    "version": "0.1.1",
                    "protocol": read_protocol_version(),
                    "notes": "### Fixed\n- Different",
                    "assets": {
                        "linux-x86_64": "https://example.com/linux-x86_64",
                        "linux-aarch64": "https://example.com/linux-aarch64",
                        "macos-x86_64": "https://example.com/macos-x86_64",
                        "macos-aarch64": "https://example.com/macos-aarch64",
                        "windows-x86_64": "https://example.com/windows-x86_64.zip",
                    },
                    "sha256": release_sha256(),
                },
                {
                    "version": "0.1.1",
                    "protocol": read_protocol_version(),
                    "notes": "### Fixed\n- One",
                    "assets": {
                        "linux-x86_64": "https://example.com/linux-x86_64",
                        "linux-aarch64": "https://example.com/linux-aarch64",
                        "macos-x86_64": "https://example.com/macos-x86_64",
                        "macos-aarch64": "https://example.com/macos-aarch64",
                        "windows-x86_64": "https://example.com/windows-x86_64.zip",
                    },
                    "sha256": release_sha256(),
                },
                "test manifest",
            )

    def test_canonicalize_manifest_requires_protocol(self) -> None:
        with self.assertRaisesRegex(ChangelogError, "missing an integer protocol"):
            canonicalize_manifest(
                {
                    "version": "0.1.1",
                    "notes": "### Fixed\n- One",
                    "assets": default_release_assets("0.1.1"),
                },
                "test manifest",
            )

    def test_ensure_manifest_matches_expected_rejects_different_protocol(self) -> None:
        actual = {
            "version": "0.1.1",
            "protocol": read_protocol_version() + 1,
            "notes": "### Fixed\n- One",
            "assets": release_assets("0.1.1"),
            "sha256": release_sha256(),
        }
        expected = {
            "version": "0.1.1",
            "protocol": read_protocol_version(),
            "notes": "### Fixed\n- One",
            "assets": release_assets("0.1.1"),
            "sha256": release_sha256(),
        }

        with self.assertRaisesRegex(ChangelogError, "does not match"):
            ensure_manifest_matches_expected(actual, expected, "test manifest")


class PublicReleaseRepositoryTests(unittest.TestCase):
    REPO = "hyper-0x/h0x-ADE-Runtime-Releases"
    LATEST = f"https://github.com/{REPO}/releases/latest/download/"

    def read(self, path: str) -> str:
        # Text mode turns CRLF into LF, so a Windows checkout reads the same.
        return (Path(__file__).resolve().parents[1] / path).read_text(encoding="utf-8")

    def test_every_client_fetches_from_the_public_release_repository(self) -> None:
        self.assertEqual(DEFAULT_LIVE_MANIFEST_URL, self.LATEST + "latest.json")
        for path, constant, asset in (
            ("src/update.rs", "UPDATE_MANIFEST_URL", "latest.json"),
            ("src/remote/attach.rs", "UPDATE_MANIFEST_URL", "latest.json"),
            ("src/detect/manifest_update.rs", "CATALOG_URL", "agent-detection.toml"),
        ):
            with self.subTest(path=path):
                urls = re.findall(rf'const {constant}: &str =\s*"([^"]*)";', self.read(path))
                self.assertEqual(urls, [self.LATEST + asset])

        for path, asset in (
            ("distribution/install.sh", "latest.json"),
            ("distribution/install.ps1", "latest.json"),
            ("distribution/install.cmd", "install.ps1"),
        ):
            with self.subTest(path=path):
                text = self.read(path)
                self.assertIn(f'{self.LATEST}{asset}"', text)
                self.assertNotRegex(text, r"(?i)vjk7989|buckleson")
                repos = re.findall(r"github\.com/([^/\s]+/[^/\s]+)/releases", text)
                self.assertEqual(set(repos), {self.REPO})

    def test_release_workflow_names_public_assets_but_releases_in_the_source_repository(self) -> None:
        workflow = self.read(".github/workflows/release.yml")
        command = re.search(r"changelog\.py release-latest-json((?:.*\\\n)+.*)", workflow)
        self.assertIsNotNone(command)
        self.assertEqual(re.findall(r"--repo\s+(\S+)", command[1]), [self.REPO])

        # Without a `repository:` input the action releases in the repository it runs in.
        _, action, release_step = workflow.partition("uses: softprops/action-gh-release@")
        self.assertTrue(action)
        self.assertNotRegex(release_step, r"(?m)^\s*repository:")


if __name__ == "__main__":
    unittest.main()
