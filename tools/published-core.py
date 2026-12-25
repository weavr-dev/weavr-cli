"""Fetches the published weavr-core for this computer, for the tests of this repository.

    python tools/published-core.py <folder>

Checks its SHA-256 and prints the path of the program, for WEAVR_CORE. Nothing is installed.

It comes from the release `edge` of the weavr repository, which holds the builds that weavr.dev
offers. weavr.dev itself answers some build machines with a page for browsers.
"""
import hashlib, io, json, pathlib, platform, subprocess, sys, tarfile, urllib.error, urllib.request, zipfile

RELEASE = "https://github.com/weavr-dev/weavr/releases/download/edge/"


def stop(why):
    sys.exit(f"The published core could not be fetched: {why}.\n"
             "This is not about your change. Please try again later.")


def get(name):
    asked = urllib.request.Request(RELEASE + name, headers={"User-Agent": "weavr-cli-tests"})
    try:
        with urllib.request.urlopen(asked, timeout=60) as reply:
            return reply.read()
    except (urllib.error.URLError, OSError) as error:
        stop(f"{RELEASE}{name}: {error}")


def published():
    """The builds by system, from the list of the release."""
    answer = get("manifest.json")
    try:
        return json.loads(answer)["targets"]
    except (ValueError, KeyError, TypeError):
        stop(f"{RELEASE}manifest.json is no list of builds but starts with {answer[:60]!r}")


def is_what_was_listed(data, listed, name):
    if hashlib.sha256(data).hexdigest() != listed.lower():
        stop(f"{name} is damaged, or not the one in the list")


def main(folder):
    system = {"win32": "windows", "darwin": "macos"}.get(sys.platform, "linux")
    machine = "aarch64" if platform.machine().lower() in ("arm64", "aarch64") else "x86_64"
    target = f"{system}-{machine}"
    builds = published()
    if target not in builds:
        sys.exit(f"No core is published for {target}, only for {', '.join(sorted(builds))}. "
                 "Build one in the weavr repository and name it in WEAVR_CORE.")
    build = builds[target]
    packed = get(build["file"])
    is_what_was_listed(packed, build["sha256"], build["file"])
    if system == "windows":
        name = "weavr-core.exe"
        data = zipfile.ZipFile(io.BytesIO(packed)).read(name)
    else:
        name = "weavr-core"
        data = tarfile.open(fileobj=io.BytesIO(packed)).extractfile(name).read()
    is_what_was_listed(data, build["programs"]["weavr-core"], name)
    # Only the core: a `weavr` beside it is not the one to test.
    program = pathlib.Path(folder).resolve() / name
    program.parent.mkdir(parents=True, exist_ok=True)
    program.write_bytes(data)
    program.chmod(0o755)
    said = subprocess.run([str(program), "--version"], check=True, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE)
    print("tests run with", said.stdout.decode().strip(), file=sys.stderr)
    print(program.as_posix())


if len(sys.argv) != 2:
    sys.exit(__doc__)
main(sys.argv[1])
