//! TV-wide receiver preferences and the opt-in DD+ capability workaround for legacy ARC receivers.
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn flag(root: &str, name: &str) -> PathBuf {
    PathBuf::from(format!("{root}{}/{name}", crate::data::DIR))
}

const ADVANCED: &str = "ADVANCED_AUDIO_PASSTHROUGH";
const PREFER_EAC3: &str = "PREFER_EAC3_DTS_HD";

/// Receiver policy belongs to the TV, not the active profile. Retain the old device/owner
/// preference until the new switch is explicitly set (including Off).
pub fn advanced_passthrough(root: &str) -> bool {
    match std::fs::read(flag(root, ADVANCED)).as_deref() {
        Ok(b"on") => true,
        Ok(b"off") => false,
        _ => crate::data::Prefs::load(root).lossless,
    }
}

pub fn toggle_advanced(root: &str) -> std::io::Result<()> {
    let value: &[u8] = if advanced_passthrough(root) { b"off" } else { b"on" };
    std::fs::write(flag(root, ADVANCED), value)
}

pub fn prefer_eac3(root: &str) -> bool {
    flag(root, PREFER_EAC3).is_file()
}

pub fn toggle_prefer_eac3(root: &str) -> std::io::Result<()> {
    toggle_flag(root, PREFER_EAC3)
}

pub fn enabled(root: &str) -> bool {
    flag(root, "FORCE_EAC3_ARC").is_file()
}

pub fn toggle(root: &str) -> std::io::Result<()> {
    toggle_flag(root, "FORCE_EAC3_ARC")
}

fn toggle_flag(root: &str, name: &str) -> std::io::Result<()> {
    let path = flag(root, name);
    if path.is_file() {
        std::fs::remove_file(path)
    } else {
        std::fs::write(path, b"")
    }
}

fn luna(uri: &str, args: &Value) -> Option<Value> {
    let out = Command::new("/usr/bin/luna-send")
        .args(["-n", "1", "-w", "3000", uri])
        .arg(args.to_string())
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let reply: Value = serde_json::from_slice(&out.stdout).ok()?;
    (reply["returnValue"] == true).then_some(reply)
}

/// Preserve all reported receiver SADs and format names. Never alter eARC or invent a baseline
/// when the service has not supplied one. The added SAD advertises 6 channels at 32/44.1/48 kHz.
fn override_args(state: &Value) -> Option<Value> {
    if state["returnValue"] != true || state["arcActivation"] != "ARC" {
        return None;
    }
    let mut caps = state["earcCapability"].as_array()?.clone();
    if caps.is_empty() || caps.iter().any(|v| !v.is_string()) || caps.iter().any(|v| v == "DD+") {
        return None;
    }
    let rows = state["advancedEarcCapability"].as_array()?;
    if rows.is_empty() {
        return None;
    }
    let mut sads = String::new();
    let mut has_ddp = false;
    for row in rows {
        let sad = row["hexSAD"].as_str()?;
        if sad.len() != 6 || !sad.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let first = u8::from_str_radix(&sad[..2], 16).ok()?;
        has_ddp |= (first >> 3) & 0xf == 10;
        sads.push_str(sad);
    }
    if !has_ddp {
        sads.push_str("550700");
    }
    caps.push(json!("DD+"));
    Some(json!({"arcSADs": sads, "earcCapability": caps, "fixedMode": true}))
}

/// Before each built-in player Load, not on a timer. If the override is already active, leave
/// it alone. Turning the preference off stops reapplying it; a TV reboot clears the runtime state.
pub fn prepare() {
    if !cfg!(target_arch = "arm") || std::env::var_os("LAUNCHER_ROOT").is_some() || !enabled("") {
        return;
    }
    let Some(sound) = luna("luna://com.webos.service.audio/getSoundOutput", &json!({})) else {
        crate::sdl::log("ARC: could not read sound output; skipping DD+ override");
        return;
    };
    if sound["soundOutput"] != "external_arc" {
        return;
    }
    let Some(state) = luna("luna://com.webos.service.arccontroller/getARCState", &json!({})) else {
        crate::sdl::log("ARC: could not read receiver state; skipping DD+ override");
        return;
    };
    let Some(args) = override_args(&state) else {
        return;
    };
    if luna("luna://com.webos.service.arccontroller/setARCState", &args).is_some() {
        crate::sdl::log("ARC: forced DD+ receiver capability");
    } else {
        crate::sdl::log("ARC: DD+ capability override refused; continuing playback");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yamaha() -> Value {
        json!({
            "returnValue": true, "arcActivation": "ARC",
            "earcCapability": ["DTS", "DD", "PCM"],
            "advancedEarcCapability": [
                {"hexSAD": "3e1fc0"}, {"hexSAD": "150750"}, {"hexSAD": "097f07"}
            ]
        })
    }

    #[test]
    fn adds_ddp_without_removing_any_receiver_capabilities() {
        let args = override_args(&yamaha()).unwrap();
        assert_eq!(args["arcSADs"], "3e1fc0150750097f07550700");
        assert_eq!(args["earcCapability"], json!(["DTS", "DD", "PCM", "DD+"]));
        assert_eq!(args["fixedMode"], true);
        assert!(args.get("arcProfile").is_none());
    }

    #[test]
    fn does_not_reapply_to_a_receiver_that_already_advertises_ddp() {
        let mut state = yamaha();
        state["earcCapability"] = json!(["DTS", "DD", "PCM", "DD+"]);
        assert!(override_args(&state).is_none());
    }

    #[test]
    fn does_not_override_earc_or_invalid_state() {
        let mut state = yamaha();
        state["arcActivation"] = json!("eARC");
        assert!(override_args(&state).is_none());
        state = yamaha();
        state["advancedEarcCapability"][0]["hexSAD"] = json!("bad");
        assert!(override_args(&state).is_none());
        state["returnValue"] = json!(false);
        assert!(override_args(&state).is_none());
    }

    #[test]
    fn preserves_existing_ddp_sad_without_duplicating_it() {
        let mut state = yamaha();
        state["advancedEarcCapability"]
            .as_array_mut()
            .unwrap()
            .push(json!({"hexSAD": "570700"}));
        assert_eq!(override_args(&state).unwrap()["arcSADs"], "3e1fc0150750097f07570700");
    }
}
