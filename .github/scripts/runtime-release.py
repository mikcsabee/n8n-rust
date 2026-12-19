"""Select a runtime release and verify the corresponding crates.io archive."""

import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import tarfile
import time
import tomllib
from urllib.error import HTTPError
from urllib.parse import quote
from urllib.request import Request, urlopen


CRATE = "n8n-rust-runtime"
MANIFEST = f"crates/{CRATE}/Cargo.toml"
INDEX_URL = f"https://index.crates.io/n8/n-/{CRATE}"


def command(*args):
    return subprocess.check_output(args, text=True).strip()


def append(env_name, text):
    with Path(os.environ[env_name]).open("a", encoding="utf-8") as output:
        output.write(text + "\n")


def previous_package(commit):
    if not command("git", "ls-tree", commit, "--", MANIFEST):
        return None, False

    package = tomllib.loads(command("git", "show", f"{commit}:{MANIFEST}"))["package"]
    inherited = {"workspace": True}
    if inherited in (package["version"], package.get("publish")):
        workspace = tomllib.loads(command("git", "show", f"{commit}:Cargo.toml"))
        for field in ("version", "publish"):
            if package.get(field) == inherited:
                package[field] = workspace["workspace"]["package"][field]

    publish = package.get("publish", True)
    return package["version"], publish is True or (isinstance(publish, list) and "crates-io" in publish)


def candidate(before, after):
    if command("git", "rev-parse", "HEAD") != after:
        raise SystemExit("The checkout does not match the push commit")
    subprocess.run(["git", "merge-base", "--is-ancestor", before, after], check=True)
    packages = json.loads(command("cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"))["packages"]
    runtime = next(package for package in packages if package["name"] == CRATE)
    version = runtime["version"]
    old_version, old_enabled = previous_package(before)
    ref = os.environ["GITHUB_REF"]
    first_release_from_feature = ref == "refs/heads/initial-version" and version == "0.1.0"
    if runtime["publish"] != ["crates-io"] or (old_enabled and version == old_version and not first_release_from_feature):
        print("The push does not enable crates.io publishing or change the runtime version.")
        return

    if version == "0.1.0" and version in (index_entries() or {}):
        print(f"{CRATE} {version} is already registered.")
        return
    if ref == "refs/heads/main" and os.environ.get("GITHUB_REF_PROTECTED") != "true":
        raise SystemExit("The main branch must be protected before publishing")
    append("GITHUB_OUTPUT", f"version={version}")


def download(url):
    request = Request(url, headers={"User-Agent": "mikcsabee/n8n-rust release workflow", "Cache-Control": "no-cache"})
    try:
        with urlopen(request, timeout=15) as response:
            return response.read()
    except HTTPError as error:
        if error.code == 404:
            return None
        raise


def index_entries():
    index = download(INDEX_URL)
    if index is None:
        return None
    entries = [json.loads(line) for line in index.splitlines()]
    if not entries or any(entry["name"] != CRATE for entry in entries):
        raise SystemExit("Unexpected crates.io index response")
    return {entry["vers"]: entry for entry in entries}


def record(version, entry):
    if entry["yanked"]:
        raise SystemExit(f"{CRATE} {version} is yanked")
    package = f"{CRATE}-{version}"
    archive = download(f"https://static.crates.io/crates/{CRATE}/{quote(package, safe='')}.crate")
    if archive is None:
        return False
    checksum = hashlib.sha256(archive).hexdigest()
    if checksum != entry["cksum"]:
        raise SystemExit("The downloaded crate does not match the registry checksum")
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as contents:
        member = contents.getmember(f"{package}/.cargo_vcs_info.json")
        if not member.isfile():
            raise SystemExit("Invalid Cargo VCS metadata in the crate")
        vcs = json.load(contents.extractfile(member))
    commit = os.environ["GITHUB_SHA"]
    if vcs["git"]["sha1"] != commit or vcs["git"].get("dirty", False):
        raise SystemExit(f"{CRATE} {version} does not match clean commit {commit}. Review the existing version before retrying.")

    run = f"{os.environ['GITHUB_SERVER_URL']}/{os.environ['GITHUB_REPOSITORY']}/actions/runs/{os.environ['GITHUB_RUN_ID']}"
    append("GITHUB_STEP_SUMMARY", f"## [{CRATE} {version}](https://crates.io/crates/{CRATE}/{version})\n\n"
           f"- Commit `{commit}`\n- Registry SHA-256 `{checksum}`\n- [Actions run]({run})")
    return True


def check(version, bootstrap):
    entries = index_entries()
    if entries is not None and version in entries:
        if not record(version, entries[version]):
            raise SystemExit("The crate is indexed, but its archive is still unavailable. Rerun after propagation.")
        return

    if bootstrap and entries is not None:
        raise SystemExit("The crate name is already registered. Verify ownership and configure Trusted Publishing.")
    if not bootstrap and entries is None:
        raise SystemExit("The crate is absent from the index. Complete the first release before using Trusted Publishing.")
    append("GITHUB_OUTPUT", "publish=true")


def confirm(version):
    for attempt in range(13):
        if attempt:
            time.sleep(5)
        entries = index_entries()
        if entries is not None and version in entries and record(version, entries[version]):
            return
    raise SystemExit(f"{CRATE} {version} did not become available. Check the registry before rerunning this Actions run.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="mode", required=True)
    detect = modes.add_parser("candidate")
    detect.add_argument("before")
    detect.add_argument("after")
    registry = modes.add_parser("check")
    registry.add_argument("version")
    registry.add_argument("--bootstrap", action="store_true")
    verify = modes.add_parser("confirm")
    verify.add_argument("version")
    args = parser.parse_args()
    if args.mode == "candidate":
        candidate(args.before, args.after)
    elif args.mode == "check":
        check(args.version, args.bootstrap)
    else:
        confirm(args.version)


if __name__ == "__main__":
    main()
