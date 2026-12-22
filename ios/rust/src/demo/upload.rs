//! The sample host's `write_bytes`: new text files only, never replacing one.

use base64::Engine as _;
use mu_front::host::files::WriteBytes;
use serde_json::Value;

/// The absolute path and text of a valid write.
pub(super) fn parse(args: &Value) -> Result<(String, String), String> {
    let write: WriteBytes = serde_json::from_value(args.clone()).map_err(|e| format!("write_bytes: {e}"))?;
    let shown = write.path.display().to_string();
    if !write.path.is_absolute() {
        return Err(format!("{shown} is not an absolute path"));
    }
    let data =
        base64::engine::general_purpose::STANDARD.decode(&write.data_b64).map_err(|e| format!("bad file data: {e}"))?;
    let text = String::from_utf8(data).map_err(|_| format!("{shown}: the sample workspace stores text files only"))?;
    Ok((shown, text))
}
