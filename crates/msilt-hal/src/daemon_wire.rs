//! Directional IPC v1 framing for the native pipe host.

use std::io::{self, Write};

use msilt_core::{
    FRAME_HEADER_LEN, FrameError, IpcEvent, IpcRequest, IpcResponse, MAX_FRAME_PAYLOAD,
};
use serde::Serialize;

#[path = "daemon_wire_request.rs"]
mod request;

#[derive(Serialize)]
#[serde(tag = "type", content = "message", rename_all = "camelCase")]
pub enum Outgoing<'a> {
    Response(&'a IpcResponse),
    Event(&'a IpcEvent),
}

pub fn decode_request(input: &[u8]) -> Result<Option<(IpcRequest, usize)>, FrameError> {
    let Some(header) = input.first_chunk::<FRAME_HEADER_LEN>() else {
        return Ok(None);
    };
    let len = u32::from_le_bytes(*header);
    if len == 0 || len as usize > MAX_FRAME_PAYLOAD {
        return Err(FrameError::InvalidLength(len));
    }
    let end = FRAME_HEADER_LEN + len as usize;
    let Some(body) = input.get(FRAME_HEADER_LEN..end) else {
        return Ok(None);
    };
    let request = request::decode(body)?;
    Ok(Some((request, end)))
}

pub fn encode_reply(message: Outgoing<'_>, output: &mut Vec<u8>) -> Result<(), FrameError> {
    output.clear();
    output.extend_from_slice(&[0; FRAME_HEADER_LEN]);
    let mut writer = FrameWriter {
        output,
        overflow: false,
    };
    if let Err(error) = serde_json::to_writer(&mut writer, &message) {
        writer.output.clear();
        return Err(if writer.overflow {
            FrameError::TooLarge
        } else {
            FrameError::Json(error)
        });
    }
    let len = (writer.output.len() - FRAME_HEADER_LEN) as u32;
    writer.output[..FRAME_HEADER_LEN].copy_from_slice(&len.to_le_bytes());
    Ok(())
}

struct FrameWriter<'a> {
    output: &'a mut Vec<u8>,
    overflow: bool,
}

impl Write for FrameWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_FRAME_PAYLOAD + FRAME_HEADER_LEN - self.output.len() {
            self.overflow = true;
            return Err(io::Error::other("IPC frame too large"));
        }
        self.output.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use msilt_core::{IpcCommand, IpcMessage, IpcReply, IpcResult, encode_frame};

    #[test]
    fn directional_framing_matches_v1_at_the_pipe_boundary() {
        let request = IpcRequest {
            id: 12,
            ttl_ms: Some(700),
            command: IpcCommand::GetSystemTools {},
        };
        let encoded = encode_frame(&IpcMessage::Request(request.clone())).unwrap();
        for cut in 0..encoded.len() {
            assert!(decode_request(&encoded[..cut]).unwrap().is_none());
        }
        assert_eq!(
            decode_request(&encoded).unwrap(),
            Some((request, encoded.len()))
        );
        let response = IpcResponse {
            id: 12,
            result: IpcResult::Ok {
                reply: IpcReply::SystemTools {
                    startup: Default::default(),
                    oem: Default::default(),
                },
            },
        };
        let mut bounded = Vec::new();
        encode_reply(Outgoing::Response(&response), &mut bounded).unwrap();
        assert_eq!(
            bounded,
            encode_frame(&IpcMessage::Response(response)).unwrap()
        );
        assert!(decode_request(&bounded).is_err());
    }

    #[test]
    fn compact_decoder_matches_every_command_and_assoc_action() {
        use msilt_core::*;
        let mut commands=vec![
            IpcCommand::Hello { version:1,client:ClientKind::Cli },IpcCommand::GetSnapshot {},
            IpcCommand::SetSubscriptions { topics:Subscriptions::default() },
            IpcCommand::Control { expected_revision:3,change:ControlChange::SetKeyboardLighting { zones:[Rgb8 { r:0,g:0,b:0 };KEYBOARD_ZONE_COUNT],effect:KeyboardEffect::Static,speed:KeyboardSpeed::Medium } },
            IpcCommand::ReleaseManualOverride { expected_revision:4,target:ControlTarget::FanCurve { channel:FanChannel::Gpu } },
            IpcCommand::ResetFanMode { expected_revision:3 },IpcCommand::GetConfig {},
            IpcCommand::SetConfig { expected_revision:3,config:AppConfig::default() },IpcCommand::GetSystemTools {},
            IpcCommand::SetStartup { enabled:false },IpcCommand::ManageOem { action:OemAction::RestoreBackup {} },
            IpcCommand::GetAutomationRules {},IpcCommand::SetAutomationRuleEnabled { id:"测试\\rule".into(),enabled:true },
            IpcCommand::AddAutomationPreset { preset:AutomationPreset::BatterySilent60Hz },IpcCommand::DeleteAutomationRule { id:"a".into() },
            IpcCommand::DryRunAutomation {},IpcCommand::TestOsd {},IpcCommand::GetFileAssocState {},IpcCommand::GetFileAssocCandidates { ext:".jpg".into() },
        ];
        for action in [
            FileAssocAction::SetDefault { ext:".jpg".into(),prog_id:r"Applications\照片.exe".into(),lock:true },
            FileAssocAction::SetCustomExe { ext:".png".into(),exe_path:r"C:\Photo.exe".into(),display_name:None,lock:false },
            FileAssocAction::ApplyCategoryDefault { category:FileAssocCategory::Images,prog_id:"Photos".into(),lock:false },
            FileAssocAction::ApplyCategoryCustomExe { category:FileAssocCategory::Custom,exe_path:r"C:\Photo.exe".into(),display_name:Some("照片".into()),lock:true },
            FileAssocAction::SetLock { ext:".jpg".into(),locked:true },FileAssocAction::LockAllCategory { category:FileAssocCategory::Images,locked:true },
            FileAssocAction::LockAll { locked:false },FileAssocAction::SetGuardConfig { enabled:true,acl_lock:false },
            FileAssocAction::AddExtension { ext:".msilt_unit_probe".into(),category:FileAssocCategory::Custom },
            FileAssocAction::RemoveExtension { ext:".msilt_unit_probe".into() },FileAssocAction::SaveSnapshot {},FileAssocAction::RestoreSnapshot {},FileAssocAction::EnforceNow {},FileAssocAction::ClearEvents {},
        ] { commands.push(IpcCommand::ManageFileAssoc { action }); }
        for command in commands {
            let r=IpcRequest { id:7,ttl_ms:Some(123),command };
            let bytes=encode_frame(&IpcMessage::Request(r.clone())).unwrap();
            assert_eq!(decode_request(&bytes).unwrap(),Some((r,bytes.len())));
        }
    }
    #[test]
    fn compact_decoder_rejects_duplicate_unknown_and_wrong_fields() {
        for body in [
            r#"{"type":"request","type":"request","message":{}}"#,
            r#"{"type":"request","message":{"id":1,"command":{"op":"getSnapshot","enabled":true}}}"#,
            r#"{"type":"request","message":{"id":1,"command":{"op":"getSnapshot","op":"getSnapshot"}}}"#,
            r#"{"type":"request","message":{"id":1,"command":{"op":"manageFileAssoc","action":{"action":"setLock","ext":".jpg","locked":true,"extra":1}}}}"#,
            r#"{"type":"request","message":{"id":1,"command":{"op":"setStartup","enabled":null}}}"#,
        ] {
            let mut bytes=(body.len() as u32).to_le_bytes().to_vec(); bytes.extend_from_slice(body.as_bytes());
            assert!(decode_request(&bytes).is_err());
        }
    }
}
