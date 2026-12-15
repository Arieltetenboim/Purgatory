//! Channel change dialogs (MMO overhaul Phase 3, ADR-0081).
//!
//! Channel change is opened from Settings (not the `C` Attributes shortcut).
//! Destination selection uses the authoritative Channel window, not a fixed
//! three-button picker. While the network runtime reconnects with the ticket,
//! a "Changing channel" dialog covers the game; open windows stay open. A
//! refusal is shown with its reason.

use crate::ui_dialog::{DialogAction, DialogButton, MessageDialogRequest, MessageDialogResult};

pub(crate) const CHANNEL_TRANSFER_DIALOG_ID: u64 = 0xC4A7_0002;
pub(crate) const CHANNEL_REFUSED_DIALOG_ID: u64 = 0xC4A7_0003;

/// The loading screen while the runtime reconnects.
pub(crate) fn transfer_dialog(channel: u32) -> MessageDialogRequest {
    MessageDialogRequest {
        id: CHANNEL_TRANSFER_DIALOG_ID,
        title: "Changing Channel".into(),
        body: format!("Moving to Channel {channel}..."),
        buttons: vec![DialogButton::new("Please wait", DialogAction::Custom(0))],
        default_action: None,
        cancel_action: None,
        dismissible: false,
    }
}

pub(crate) fn refused_dialog(
    reason: purgatory_protocol::ChangeChannelRejection,
) -> MessageDialogRequest {
    use purgatory_protocol::ChangeChannelRejection as R;
    let why = match reason {
        R::Cooldown => "Please wait a few seconds before changing channel again.",
        R::SameChannel => "You are already on that channel.",
        R::UnknownChannel => "That channel is not registered or not running.",
        R::ChannelDown => "That channel is not available right now.",
        R::ChannelFull => "That channel is full.",
        R::Busy => "Finish what you are doing, then try again.",
        R::DirectorUnavailable | R::Unavailable => "Channel change is not available right now.",
        R::StorageFailure => "Your character could not be saved; you stay on this channel.",
    };
    MessageDialogRequest {
        id: CHANNEL_REFUSED_DIALOG_ID,
        title: "Change Channel".into(),
        body: why.into(),
        buttons: vec![DialogButton::new("OK", DialogAction::Ok)],
        default_action: Some(DialogAction::Ok),
        cancel_action: Some(DialogAction::Ok),
        dismissible: true,
    }
}

/// Results of the dialogs this module owns (consumed, no further action).
pub(crate) fn owns(result: MessageDialogResult) -> bool {
    matches!(
        result.id,
        CHANNEL_TRANSFER_DIALOG_ID | CHANNEL_REFUSED_DIALOG_ID
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_and_refusal_dialogs_fit_the_dialog_rules() {
        let loading = transfer_dialog(2);
        assert!(!loading.dismissible);
        assert!((1..=3).contains(&loading.buttons.len()));
        for reason in 1..=9 {
            let reason = purgatory_protocol::ChangeChannelRejection::from_u8(reason).unwrap();
            assert_eq!(refused_dialog(reason).buttons.len(), 1);
        }
    }

    #[test]
    fn owns_only_transfer_and_refusal_dialogs() {
        assert!(owns(MessageDialogResult {
            id: CHANNEL_TRANSFER_DIALOG_ID,
            action: DialogAction::Custom(0),
        }));
        assert!(owns(MessageDialogResult {
            id: CHANNEL_REFUSED_DIALOG_ID,
            action: DialogAction::Ok,
        }));
        assert!(!owns(MessageDialogResult {
            id: 0xDEAD,
            action: DialogAction::Ok,
        }));
    }
}
