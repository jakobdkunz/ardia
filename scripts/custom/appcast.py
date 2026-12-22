import os
import re
import shutil
import subprocess
import sys
import xml.etree.ElementTree as ET
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SPARKLE = "{http://www.andymatuschak.org/xml-namespaces/sparkle}"
BASE_COUNT = 3
FAILURES = (OSError, ValueError, ET.ParseError, subprocess.SubprocessError)


def previous_builds(repository, build):
    tags = subprocess.check_output([
        "gh", "api", f"repos/{repository}/releases?per_page=10",
        "--jq", ".[] | select(.draft == false and .prerelease == false) | .tag_name",
    ], text=True, timeout=45)
    builds = [tag[6:] for tag in tags.splitlines() if re.fullmatch(r"build-[0-9]{12}", tag)]
    return sorted((b for b in builds if b < build), reverse=True)[:BASE_COUNT]


def item_for(feed, build):
    items = ET.parse(feed).findall("./channel/item")
    if len(items) != 1 or items[0].findtext(SPARKLE + "version") != build:
        raise ValueError(f"expected one appcast item for build {build}")
    return items[0]


def verify(enclosure, path, url, verifier, public_key):
    if enclosure is None or enclosure.get("url") != url:
        raise ValueError(f"missing or incorrect URL for {path.name}")
    size = path.stat().st_size
    if not size or enclosure.get("length") != str(size):
        raise ValueError(f"incorrect length for {path.name}")
    signature = enclosure.get(SPARKLE + "edSignature", "")
    if not signature or subprocess.run([verifier, "verify", path, signature, public_key]).returncode:
        raise ValueError(f"invalid Sparkle signature for {path.name}")


def fetch(url, path):
    subprocess.run(["curl", "-fsSL", "--retry", "2", "--connect-timeout", "15",
                    "--max-time", "180", "-o", path, url], check=True, timeout=360)


def prepare_base(old, prefix, work, cache, verifier, public_key):
    name = f"Ardia-{old}.zip"
    url = f"{prefix}build-{old}/"
    feed = work / f"{old}.xml"
    archive = work / f"{old}.zip"
    fetch(url + "appcast.xml", feed)
    enclosure = item_for(feed, old).find("enclosure")
    if (cache / name).is_file():
        shutil.copyfile(cache / name, archive)
        try:
            verify(enclosure, archive, url + name, verifier, public_key)
            return
        except FAILURES:
            archive.unlink()
    fetch(url + name, archive)
    verify(enclosure, archive, url + name, verifier, public_key)


def make_delta(old, work, app, size, feed):
    subprocess.run([ROOT / "scripts/release/sparkle-delta.sh", work, app, str(size), old],
                   check=True, timeout=600)
    status, detail = (work / f"{old}.result").read_text().strip().split(" ", 1)
    if status != "built":
        raise ValueError(detail)
    patch = work / detail.split(" ", 1)[0]
    if not 0 < patch.stat().st_size < size:
        raise ValueError("patch does not save space")
    patch.rename(feed / patch.name)
    (work / f"{old}.zip").rename(feed / f"Ardia-{old}.zip")


def generate(work, archive, build, prefix, bases, verifier, public_key):
    feed = work / "feed"
    home = work / "home"
    home.mkdir(exist_ok=True)
    xml = feed / "appcast.xml"
    subprocess.run([
        Path(os.environ["SPARKLE_BIN"]) / "generate_appcast", "--ed-key-file", os.environ["SPARKLE_KEY_FILE"],
        "--download-url-prefix", prefix, "--versions", build, "--maximum-deltas", str(len(bases)),
        "-o", xml, feed,
    ], check=True, timeout=600, env=dict(os.environ, HOME=str(home), CFFIXED_USER_HOME=str(home)))
    item = item_for(xml, build)
    verify(item.find("enclosure"), archive, prefix + archive.name, verifier, public_key)
    patches = []
    for enclosure in item.findall(SPARKLE + "deltas/enclosure"):
        old = enclosure.get(SPARKLE + "deltaFrom")
        if old not in bases:
            raise ValueError(f"unexpected delta from {old}")
        patch = feed / f"Ardia{build}-{old}.delta"
        verify(enclosure, patch, prefix + patch.name, verifier, public_key)
        patches.append(patch)
    if len(set(patches)) != len(patches):
        raise ValueError("duplicate patch in appcast")
    if len(patches) < len(bases):
        print(f"::warning::Sparkle included {len(patches)} of {len(bases)} prepared patches")
    return patches


def cache_release(cache, archive):
    cache.mkdir(exist_ok=True)
    shutil.copyfile(archive, cache / archive.name)
    for path in sorted(cache.glob("Ardia-*.zip"), reverse=True)[BASE_COUNT:]:
        path.unlink()


def main(app, out, work):
    build = os.environ["BUILD"]
    prefix = os.environ["DOWNLOAD_PREFIX"]
    archive = out / f"Ardia-{build}.zip"
    cache = Path(os.environ.get("RUNNER_TOOL_CACHE", work)) / "ardia-custom-zips"
    verifier = work / "ed25519"
    public_key = (ROOT / "scripts/custom/sparkle-public-key").read_text().strip()
    subprocess.run(["swiftc", "-module-cache-path", work / "modules",
                    ROOT / ".agents/skills/release/scripts/ed25519.swift", "-o", verifier], check=True)
    feed = work / "feed"
    feed.mkdir()
    shutil.copyfile(archive, feed / archive.name)
    bases = []
    try:
        previous = previous_builds(os.environ["GITHUB_REPOSITORY"], build)
    except (KeyError, *FAILURES) as error:
        print(f"::warning::Could not list earlier builds: {error}")
        previous = []
    releases = prefix.removesuffix(f"build-{build}/")
    with ThreadPoolExecutor(max_workers=BASE_COUNT) as pool:
        jobs = {
            old: pool.submit(prepare_base, old, releases, work, cache, verifier, public_key)
            for old in previous
        }
        for old, job in jobs.items():
            try:
                job.result()
                make_delta(old, work, app, archive.stat().st_size, feed)
                bases.append(old)
            except FAILURES as error:
                print(f"::warning::Skipping delta from {old}: {error}")
    try:
        patches = generate(work, archive, build, prefix, bases, verifier, public_key)
    except FAILURES as error:
        if not bases:
            raise
        print(f"::warning::Rebuilding appcast with the full update only: {error}")
        shutil.rmtree(feed)
        feed.mkdir()
        shutil.copyfile(archive, feed / archive.name)
        patches = generate(work, archive, build, prefix, [], verifier, public_key)
    for patch in patches:
        print(f"Publishing {patch.name} ({patch.stat().st_size} bytes)")
        shutil.move(patch, out / patch.name)
    shutil.move(feed / "appcast.xml", out / "appcast.xml")
    if "RUNNER_TOOL_CACHE" in os.environ:
        try:
            cache_release(cache, archive)
        except OSError as error:
            print(f"::warning::Could not cache the release archive: {error}")


if __name__ == "__main__":
    main(*(Path(arg).resolve() for arg in sys.argv[1:]))
