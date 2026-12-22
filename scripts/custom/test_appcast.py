import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import appcast


class CustomUpdates(unittest.TestCase):
    build = "202612222000"
    old = "202612192003"
    prefix = f"https://example.org/releases/download/build-{build}/"

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.work = Path(tmp.name)
        self.out = self.work / "dist"
        self.out.mkdir()
        self.zip = f"Ardia-{self.build}.zip"
        self.delta = f"Ardia{self.build}-{self.old}.delta"
        (self.out / self.zip).write_bytes(b"full")
        self.env = patch.dict(os.environ, {
            "BUILD": self.build, "DOWNLOAD_PREFIX": self.prefix, "GITHUB_REPOSITORY": "example/ardia",
            "SPARKLE_BIN": "bin", "SPARKLE_KEY_FILE": "key", "RUNNER_TOOL_CACHE": str(self.work),
        }, clear=True)
        self.env.start()
        self.addCleanup(self.env.stop)

    def test_only_three_earlier_timestamped_releases_are_used(self):
        tags = "\n".join(f"build-{b}" for b in [
            self.build, "202612230000", "202612120000", "202612140000", "202612150000", self.old, "invalid",
        ])
        with patch.object(appcast.subprocess, "check_output", return_value=tags):
            self.assertEqual(appcast.previous_builds("example/ardia", self.build),
                             [self.old, "202612150000", "202612140000"])

    def run_package(self, *, patch_signature="valid", zip_signature="valid", skip=False):
        def command(args, **kwargs):
            if args[1] == "verify":
                return appcast.subprocess.CompletedProcess(args, int(args[3] != "valid"))
            if "--maximum-deltas" in args:
                feed = args[-1]
                self.assertEqual(args[args.index("--versions") + 1], self.build)
                body = ""
                if args[args.index("--maximum-deltas") + 1] == "1":
                    (feed / self.delta).write_bytes(b"d")
                    body = f'<s:deltas><enclosure url="{self.prefix}{self.delta}" length="1" s:deltaFrom="{self.old}" s:edSignature="{patch_signature}"/></s:deltas>'
                (feed / "appcast.xml").write_text(
                    f'<rss xmlns:s="{appcast.SPARKLE[1:-1]}"><channel><item><s:version>{self.build}</s:version>'
                    f'<enclosure url="{self.prefix}{self.zip}" length="4" s:edSignature="{zip_signature}"/>'
                    f'{body}</item></channel></rss>'
                )

        with patch.object(appcast, "previous_builds", return_value=[self.old]), \
             patch.object(appcast, "prepare_base", side_effect=ValueError("bad base") if skip else None), \
             patch.object(appcast, "make_delta"), patch.object(appcast.subprocess, "run", command):
            appcast.main(self.work / "Ardia.app", self.out, self.work)

    def test_signed_delta_and_full_update_are_published_together(self):
        self.run_package()
        self.assertEqual({p.name for p in self.out.iterdir()}, {self.zip, self.delta, "appcast.xml"})
        self.assertIn(self.delta, (self.out / "appcast.xml").read_text())

    def test_bad_patch_is_removed_from_both_feed_and_uploads(self):
        self.run_package(patch_signature="invalid")
        self.assertEqual({p.name for p in self.out.iterdir()}, {self.zip, "appcast.xml"})
        self.assertNotIn("deltaFrom", (self.out / "appcast.xml").read_text())

    def test_invalid_prior_archive_still_allows_a_full_update(self):
        self.run_package(skip=True)
        self.assertNotIn("deltaFrom", (self.out / "appcast.xml").read_text())

    def test_unsigned_full_update_stops_publication(self):
        with self.assertRaisesRegex(ValueError, "invalid Sparkle signature"):
            self.run_package(zip_signature="")
        self.assertFalse((self.out / "appcast.xml").exists())
