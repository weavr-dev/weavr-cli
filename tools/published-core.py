"""Fetches the published weavr-core for this computer, for the tests of this repository.

    python tools/published-core.py <folder>

Checks its SHA-256 and prints the path of the program, for WEAVR_CORE. Nothing is installed.
"""
import hashlib, io, json, pathlib, platform, subprocess, sys, tarfile, urllib.request, zipfile

LIST = "https://weavr.dev/releases/latest.json"


def get(url):
    if not url.startswith("https://weavr.dev/"):
        sys.exit(f"not an address of weavr.dev: {url}")
    asked = urllib.request.Request(url, headers={"User-Agent": "weavr-cli-tests"})
    with urllib.request.urlopen(asked, timeout=60) as reply:
        return reply.read()


def main(folder):
    system = {"win32": "windows", "darwin": "macos"}.get(sys.platform, "linux")
    machine = "aarch64" if platform.machine().lower() in ("arm64", "aarch64") else "x86_64"
    target = f"{system}-{machine}"
    builds = json.loads(get(LIST))["targets"]
    if target not in builds:
        sys.exit(f"no core is published for {target}: build one in the weavr repository")
    packed = get(builds[target]["url"])
    if hashlib.sha256(packed).hexdigest() != builds[target]["sha256"].lower():
        sys.exit("the download is damaged or was changed")
    if system == "windows":
        name = "weavr-core.exe"
        data = zipfile.ZipFile(io.BytesIO(packed)).read(name)
    else:
        name = "weavr-core"
        data = tarfile.open(fileobj=io.BytesIO(packed)).extractfile(name).read()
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
