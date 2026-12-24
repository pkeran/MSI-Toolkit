//! Borrow nested JSON instead of materializing serde's tagged-enum Content tree.
//! Direct field decoding keeps the daemon small and rejects duplicate/extra fields.
use msilt_core::*;
use serde::{
    Deserialize, Deserializer,
    de::{self, DeserializeOwned, MapAccess, Visitor},
};
use serde_json::{Error, value::RawValue};
use std::fmt;

struct Object<'a>(Vec<(String, &'a RawValue)>);
impl<'de> Deserialize<'de> for Object<'de> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Fields;
        impl<'de> Visitor<'de> for Fields {
            type Value = Object<'de>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a protocol object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut fields = Vec::<(String, &'de RawValue)>::new();
                while let Some((key, value)) = map.next_entry::<String, &'de RawValue>()? {
                    if fields.len() >= 32 || fields.iter().any(|(k, _)| k == &key) {
                        return Err(de::Error::custom("duplicate field or too many fields"));
                    }
                    fields.push((key, value));
                }
                Ok(Object(fields))
            }
        }
        d.deserialize_map(Fields)
    }
}
#[inline(never)]
fn invalid() -> Error {
    de::Error::custom("invalid protocol fields or variant")
}
impl<'a> Object<'a> {
    #[inline(never)]
    fn raw(&mut self, name: &str) -> Option<&'a RawValue> {
        self.0
            .iter()
            .position(|(k, _)| k == name)
            .map(|i| self.0.swap_remove(i).1)
    }
    #[inline(never)]
    fn get<T: DeserializeOwned>(&mut self, name: &str) -> Result<T, Error> {
        serde_json::from_slice(self.raw(name).ok_or_else(invalid)?.get().as_bytes())
    }
    #[inline(never)]
    fn optional<T: DeserializeOwned>(&mut self, name: &str) -> Result<Option<T>, Error> {
        self.raw(name)
            .map(|v| serde_json::from_slice(v.get().as_bytes()))
            .transpose()
    }
    #[inline(never)]
    fn nested(&mut self, name: &str) -> Result<Object<'a>, Error> {
        serde_json::from_slice(self.raw(name).ok_or_else(invalid)?.get().as_bytes())
    }
    fn end(&self) -> Result<(), Error> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(invalid())
        }
    }
}
pub(super) fn decode(bytes: &[u8]) -> Result<IpcRequest, Error> {
    let mut envelope: Object<'_> = serde_json::from_slice(bytes)?;
    if envelope.get::<String>("type")? != "request" {
        return Err(invalid());
    }
    let mut request = envelope.nested("message")?;
    envelope.end()?;
    let id = request.get("id")?;
    let ttl_ms = request.optional::<Option<u16>>("ttlMs")?.flatten();
    let command = command(request.nested("command")?)?;
    request.end()?;
    Ok(IpcRequest {
        id,
        ttl_ms,
        command,
    })
}
fn command(mut o: Object<'_>) -> Result<IpcCommand, Error> {
    let op = o.get::<String>("op")?;
    let c = match op.as_str() {
        "hello" => IpcCommand::Hello {
            version: o.get("version")?,
            client: o.get("client")?,
        },
        "getSnapshot" => IpcCommand::GetSnapshot {},
        "setSubscriptions" => IpcCommand::SetSubscriptions {
            topics: o.get("topics")?,
        },
        "control" => IpcCommand::Control {
            expected_revision: o.get("expectedRevision")?,
            change: change(o.nested("change")?)?,
        },
        "releaseManualOverride" => IpcCommand::ReleaseManualOverride {
            expected_revision: o.get("expectedRevision")?,
            target: target(o.nested("target")?)?,
        },
        "resetFanMode" => IpcCommand::ResetFanMode {
            expected_revision: o.get("expectedRevision")?,
        },
        "getConfig" => IpcCommand::GetConfig {},
        "setConfig" => IpcCommand::SetConfig {
            expected_revision: o.get("expectedRevision")?,
            config: o.get("config")?,
        },
        "getSystemTools" => IpcCommand::GetSystemTools {},
        "setStartup" => IpcCommand::SetStartup {
            enabled: o.get("enabled")?,
        },
        "manageOem" => IpcCommand::ManageOem {
            action: oem(o.nested("action")?)?,
        },
        "getAutomationRules" => IpcCommand::GetAutomationRules {},
        "setAutomationRuleEnabled" => IpcCommand::SetAutomationRuleEnabled {
            id: o.get("id")?,
            enabled: o.get("enabled")?,
        },
        "addAutomationPreset" => IpcCommand::AddAutomationPreset {
            preset: o.get("preset")?,
        },
        "deleteAutomationRule" => IpcCommand::DeleteAutomationRule { id: o.get("id")? },
        "dryRunAutomation" => IpcCommand::DryRunAutomation {},
        "testOsd" => IpcCommand::TestOsd {},
        "getFileAssocState" => IpcCommand::GetFileAssocState {},
        "getFileAssocCandidates" => IpcCommand::GetFileAssocCandidates { ext: o.get("ext")? },
        "manageFileAssoc" => IpcCommand::ManageFileAssoc {
            action: assoc(o.nested("action")?)?,
        },
        _ => return Err(invalid()),
    };
    o.end()?;
    Ok(c)
}
fn target(mut o: Object<'_>) -> Result<ControlTarget, Error> {
    let kind = o.get::<String>("kind")?;
    let t = match kind.as_str() {
        "performanceMode" => ControlTarget::PerformanceMode {},
        "fanCurve" => ControlTarget::FanCurve {
            channel: o.get("channel")?,
        },
        "coolerBoost" => ControlTarget::CoolerBoost {},
        "chargeLimit" => ControlTarget::ChargeLimit {},
        "displayRefreshRate" => ControlTarget::DisplayRefreshRate {},
        "displayBrightness" => ControlTarget::DisplayBrightness {},
        "colorProfile" => ControlTarget::ColorProfile {},
        "keyboardLighting" => ControlTarget::KeyboardLighting {},
        "gpuClockOffset" => ControlTarget::GpuClockOffset {},
        _ => return Err(invalid()),
    };
    o.end()?;
    Ok(t)
}
fn change(mut o: Object<'_>) -> Result<ControlChange, Error> {
    let kind = o.get::<String>("kind")?;
    let c = match kind.as_str() {
        "setPerformanceMode" => ControlChange::SetPerformanceMode {
            mode: o.get("mode")?,
        },
        "setFanCurve" => ControlChange::SetFanCurve {
            channel: o.get("channel")?,
            curve: o.get("curve")?,
        },
        "setCoolerBoost" => ControlChange::SetCoolerBoost {
            enabled: o.get("enabled")?,
        },
        "setChargeLimit" => ControlChange::SetChargeLimit {
            percent: o.get("percent")?,
        },
        "setDisplayRefreshRate" => ControlChange::SetDisplayRefreshRate { hz: o.get("hz")? },
        "setDisplayBrightness" => ControlChange::SetDisplayBrightness {
            percent: o.get("percent")?,
        },
        "setColorProfile" => ControlChange::SetColorProfile {
            profile_id: o.get("profileId")?,
        },
        "setKeyboardLighting" => ControlChange::SetKeyboardLighting {
            zones: o.get("zones")?,
            effect: o.optional("effect")?.unwrap_or_default(),
            speed: o.optional("speed")?.unwrap_or_default(),
        },
        "setGpuClockOffset" => ControlChange::SetGpuClockOffset {
            core_mhz: o.get("coreMhz")?,
            mem_mhz: o.get("memMhz")?,
        },
        _ => return Err(invalid()),
    };
    o.end()?;
    Ok(c)
}
fn oem(mut o: Object<'_>) -> Result<OemAction, Error> {
    let action = o.get::<String>("action")?;
    let a = match action.as_str() {
        "disableAutoStart" => OemAction::DisableAutoStart {
            scope: o.get("scope")?,
        },
        "stopNow" => OemAction::StopNow {
            scope: o.get("scope")?,
        },
        "disableAndStop" => OemAction::DisableAndStop {
            scope: o.get("scope")?,
        },
        "restoreBackup" => OemAction::RestoreBackup {},
        "uninstallPackage" => OemAction::UninstallPackage {
            package: o.get("package")?,
        },
        _ => return Err(invalid()),
    };
    o.end()?;
    Ok(a)
}
fn assoc(mut o: Object<'_>) -> Result<FileAssocAction, Error> {
    let action = o.get::<String>("action")?;
    let a = match action.as_str() {
        "setDefault" => FileAssocAction::SetDefault {
            ext: o.get("ext")?,
            prog_id: o.get("prog_id")?,
            lock: o.get("lock")?,
        },
        "setCustomExe" => FileAssocAction::SetCustomExe {
            ext: o.get("ext")?,
            exe_path: o.get("exe_path")?,
            display_name: o.optional::<Option<String>>("display_name")?.flatten(),
            lock: o.get("lock")?,
        },
        "applyCategoryDefault" => FileAssocAction::ApplyCategoryDefault {
            category: o.get("category")?,
            prog_id: o.get("prog_id")?,
            lock: o.get("lock")?,
        },
        "applyCategoryCustomExe" => FileAssocAction::ApplyCategoryCustomExe {
            category: o.get("category")?,
            exe_path: o.get("exe_path")?,
            display_name: o.optional::<Option<String>>("display_name")?.flatten(),
            lock: o.get("lock")?,
        },
        "setLock" => FileAssocAction::SetLock {
            ext: o.get("ext")?,
            locked: o.get("locked")?,
        },
        "lockAllCategory" => FileAssocAction::LockAllCategory {
            category: o.get("category")?,
            locked: o.get("locked")?,
        },
        "lockAll" => FileAssocAction::LockAll {
            locked: o.get("locked")?,
        },
        "setGuardConfig" => FileAssocAction::SetGuardConfig {
            enabled: o.get("enabled")?,
            acl_lock: o.get("acl_lock")?,
        },
        "addExtension" => FileAssocAction::AddExtension {
            ext: o.get("ext")?,
            category: o.get("category")?,
        },
        "removeExtension" => FileAssocAction::RemoveExtension { ext: o.get("ext")? },
        "saveSnapshot" => FileAssocAction::SaveSnapshot {},
        "restoreSnapshot" => FileAssocAction::RestoreSnapshot {},
        "enforceNow" => FileAssocAction::EnforceNow {},
        "clearEvents" => FileAssocAction::ClearEvents {},
        _ => return Err(invalid()),
    };
    o.end()?;
    Ok(a)
}
