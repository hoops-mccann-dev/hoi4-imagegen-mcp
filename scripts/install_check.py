"""Install a published release the way a user does by hand, on a fresh machine, and check that it runs.

usage: install_check.py <tag> <target> <ext>

Downloads the archive and SHA256SUMS of <tag> with gh, checks the archive's SHA-256, unpacks it into a new folder,
then runs `hoi4-imagegen --version`, `hoi4-imagegen comfy variant controls --json` in an empty mod folder, and starts
`hoi4-imagegen-mcp` over stdio to list its tools. Exits non-zero on the first fault.
"""

import hashlib
import json
import os
import subprocess
import sys
import tarfile
import tempfile
import zipfile
from pathlib import Path

tag, target, ext = sys.argv[1:4]
name = f"hoi4-imagegen-{tag}-{target}"
archive = f"{name}.{ext}"
work = Path(tempfile.mkdtemp(prefix="install-check-"))
exe = ".exe" if "windows" in target else ""


def step(msg):
    print(f"== {msg}", flush=True)


step(f"download {archive} and SHA256SUMS of {tag}")
subprocess.run(
    ["gh", "release", "download", tag, "--repo", os.environ["GITHUB_REPOSITORY"], "--pattern", archive, "--pattern", "SHA256SUMS", "--dir", str(work)],
    check=True,
)
sums = {line.split()[1].lstrip("*"): line.split()[0] for line in (work / "SHA256SUMS").read_text().splitlines() if line.strip()}
digest = hashlib.sha256((work / archive).read_bytes()).hexdigest()
if sums.get(archive) != digest:
    sys.exit(f"SHA-256 of {archive} is {digest}, SHA256SUMS says {sums.get(archive)}")
print("checksum ok", digest)

step("unpack")
dest = work / "unpacked"
if ext == "zip":
    zipfile.ZipFile(work / archive).extractall(dest)
else:
    with tarfile.open(work / archive) as t:
        t.extractall(dest, filter="data")
bindir = dest / name
cli = bindir / f"hoi4-imagegen{exe}"
mcp = bindir / f"hoi4-imagegen-mcp{exe}"
for b in (cli, mcp):
    if not b.is_file():
        sys.exit(f"{b.name} is missing from the archive")
    if not exe:
        b.chmod(0o755)

# a scratch home, so nothing of the runner's own configuration is read
home = work / "home"
home.mkdir()
env = dict(os.environ, HOME=str(home), USERPROFILE=str(home), APPDATA=str(home / "AppData" / "Roaming"), LOCALAPPDATA=str(home / "AppData" / "Local"), XDG_CONFIG_HOME=str(home / ".config"), XDG_DATA_HOME=str(home / ".local" / "share"))
mod = work / "mod"
mod.mkdir()

step("hoi4-imagegen --version")
v = subprocess.run([str(cli), "--version"], capture_output=True, text=True, env=env, timeout=60)
print(v.stdout.strip())
if v.returncode != 0 or tag.lstrip("v") not in v.stdout:
    sys.exit(f"--version gave {v.returncode}: {v.stdout} {v.stderr}")

step("hoi4-imagegen comfy variant controls --json")
c = subprocess.run([str(cli), "comfy", "variant", "controls", "--json"], capture_output=True, text=True, env=env, cwd=mod, timeout=60)
if c.returncode != 0:
    sys.exit(f"variant controls gave {c.returncode}: {c.stdout} {c.stderr}")
controls = json.loads(c.stdout)
print("controls ok:", str(controls)[:200])

step("hoi4-imagegen-mcp lists its tools over stdio")
p = subprocess.Popen([str(mcp)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env, cwd=mod)


def send(msg):
    p.stdin.write(json.dumps(msg) + "\n")
    p.stdin.flush()


def reply(want):
    while True:
        line = p.stdout.readline()
        if not line:
            sys.exit(f"the server closed its output; stderr: {p.stderr.read()[:2000]}")
        m = json.loads(line)
        if m.get("id") == want:
            return m


send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "install-check", "version": "1"}}})
init = reply(1)
print("server:", init.get("result", {}).get("serverInfo"))
send({"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}})
send({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})
tools = [t["name"] for t in reply(2).get("result", {}).get("tools", [])]
p.stdin.close()
p.wait(timeout=30)
print(len(tools), "tools")
if "hoi4.image_portrait" not in tools:
    sys.exit(f"hoi4.image_portrait is not listed: {tools}")
step("install check passed")
