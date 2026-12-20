//! Ship one reference skill. Only explicit Codex registration writes outside the prefix.
use super::util;
use sky::json::JsonValue;
use std::fs;
use std::path::Path;

pub(super) const FILE: &str = "skills/sky-info/SKILL.md";
pub(super) const KEY: &str = "info_skill_sha256";
const BODY: &[u8] = include_bytes!("../../../skills/sky-info/SKILL.md");
const MAX_BYTES: usize = 16 * 1024;

pub(super) fn bundle(stage: &Path) -> Result<String, String> {
    let path = stage.join(FILE);
    util::ensure_dir(path.parent().unwrap(), 0o700)?;
    util::write_new(&path, BODY, 0o600)?;
    Ok(sky::sha256::hex(BODY))
}

pub(super) fn verify(root: &Path, marker: &JsonValue) -> Result<(), String> {
    // Older installations have no skill entry in INSTALL.json.
    if let Some(expected) = marker.get(KEY) {
        let (bytes, _) = util::read_operator_file(&root.join(FILE), MAX_BYTES)?
            .ok_or("Missing bundled Sky info skill")?;
        if expected.as_str() != Some(&sky::sha256::hex(&bytes)) {
            return Err("Bundled Sky info skill changed".into());
        }
    }
    Ok(())
}

pub(super) fn register(home: &Path, receipt: &Path, limit: usize) -> JsonValue {
    let path = home.join(FILE);
    let status = match register_inner(&path, receipt, limit) {
        Ok(status) => status,
        Err(error) => {
            eprintln!("Sky MCP registered, sky-info unavailable: {error}");
            "unavailable"
        }
    };
    util::obj(vec![
        ("path", util::s(path.display().to_string())),
        ("status", util::s(status)),
    ])
}

fn register_inner(path: &Path, receipt: &Path, limit: usize) -> Result<&'static str, String> {
    let (bytes, _) = util::read_operator_file(receipt, limit)?.ok_or("Missing Codex receipt")?;
    let mut record = util::parse_json(std::str::from_utf8(&bytes).map_err(|e| e.to_string())?)?;
    let digest = sky::sha256::hex(BODY);
    let folder = path.parent().ok_or("Invalid skill path")?;
    util::reject_symlink_components(path)?;
    if folder.try_exists().map_err(|e| e.to_string())? {
        // Never take over an operator's directory, even with an identical SKILL.md.
        let ours = util::get_str(&record, KEY) == Some(&digest)
            && util::read_operator_file(path, MAX_BYTES)?.is_some_and(|(file, _)| file == BODY);
        return Ok(if ours { "installed" } else { "preserved" });
    }
    util::ensure_dir(folder.parent().ok_or("Missing skills folder")?, 0o700)?;
    fs::create_dir(folder).map_err(|e| e.to_string())?;
    let result = (|| {
        util::set_mode(folder, 0o700)?;
        util::write_new(path, BODY, 0o600)?;
        // Claim only a file actually created here. On a failed receipt write
        // undo our own unchanged file, leaving concurrent edits alone.
        util::set_field(&mut record, KEY, util::s(&digest));
        if let Err(e) = util::write_operator_file(
            receipt,
            record.to_string().as_bytes(),
            Some(&sky::sha256::hex(&bytes)),
            limit,
            0o600,
        ) {
            let _ = util::remove_operator_file(path, &digest, MAX_BYTES);
            return Err(e);
        }
        Ok("installed")
    })();
    if result.is_err() {
        let _ = fs::remove_dir(folder);
    }
    result
}

pub(super) fn detach(home: &Path, receipt: &JsonValue) {
    let path = home.join(FILE);
    let digest = sky::sha256::hex(BODY);
    if util::get_str(receipt, KEY) == Some(&digest)
        && util::remove_operator_file(&path, &digest, MAX_BYTES).is_ok()
    {
        // No recursive deletion. A sibling file keeps its directory.
        let _ = fs::remove_dir(path.parent().unwrap());
    }
}
