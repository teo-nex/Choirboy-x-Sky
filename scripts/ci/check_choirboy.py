"""Offline install and reload acceptance using public documents and synthetic research."""
import hashlib
import json
from pathlib import Path
import shutil


def verify_reload(root, binary, command, embedded):
    source = Path(__file__).resolve().parents[2] / "crates/sky/choirboy"
    checkout = root / "test-checkout"
    shutil.copytree(source, checkout)
    plugin = checkout / ".claude-plugin/plugin.json"
    plugin.parent.mkdir()
    plugin.write_text('{"name":"choirboy-prompt","version":"1.5.3"}', encoding="utf-8")
    research = (checkout / "research-paths.txt").read_text(encoding="utf-8").splitlines()
    for name in research:
        doc = checkout / name
        doc.parent.mkdir(exist_ok=True, parents=True)
        doc.write_bytes(b"fixture\n")

    manifest = checkout / "artifacts/.artifact-manifest.json"
    records = json.loads(manifest.read_bytes())
    files = ["prompt.md", "security-posture.md", "lore.md", "user.md", "context/research-index.md"]
    digest = hashlib.sha256()
    for name in files + research:
        digest.update(f"path:{name}\n".encode())
        digest.update((checkout / name).read_text(encoding="utf-8").encode())
        digest.update(b"\n\0\n")
    records["source_sha256"] = digest.hexdigest()
    lore = (checkout / "lore.md").read_text(encoding="utf-8")
    parts = lore.split("\n### ")[1:]
    for section, record in zip(parts, records["projects"].values(), strict=True):
        title = section.splitlines()[0].strip()
        section = "### " + section.split("\n## ")[0].rstrip() + "\n"
        data = f"{digest.hexdigest()}\n{title}\n{section}"
        record["source_sha256"] = hashlib.sha256(data.encode()).hexdigest()
    manifest.write_bytes(json.dumps(records).encode())

    prefix = root / "local-install"
    command([binary, "install", "--prefix", prefix, "--choirboy-source", checkout])
    verify = [prefix / "bin" / binary.name, "verify", "--base", prefix]
    before = json.loads(command(verify).stdout)["choirboy"]
    assert before["mode"] == "local" and before["projects"] == 12
    assert before["history_sha256"] == embedded["history_sha256"]
    assert before["context_sha256"] == embedded["context_sha256"]
    record = records["projects"]["10-agent-memory-choirboy-prompt"]
    dossier = checkout / "artifacts" / record["path"]
    text = dossier.read_text(encoding="utf-8") + "\nCalibration label for testing.\n"
    dossier.write_bytes(text.encode())
    failure = command(verify, code=2)
    assert "CHOIRBOY_CONTEXT_MISMATCH" in failure.stderr + failure.stdout
    record["artifact_sha256"] = hashlib.sha256(text.encode()).hexdigest()
    manifest.write_bytes(json.dumps(records).encode())
    after = json.loads(command(verify).stdout)["choirboy"]
    assert before["history_sha256"] != after["history_sha256"]
    assert before["context_sha256"] == after["context_sha256"]
    assert after["message_bytes"] > before["message_bytes"]
    (checkout / research[0]).write_bytes(b"changed\n")
    failure = command(verify, code=2)
    assert "CHOIRBOY_STALE_ARTIFACTS" in failure.stderr + failure.stdout
