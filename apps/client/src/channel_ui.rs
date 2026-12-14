//! Channel change dialogs (MMO overhaul Phase 3, ADR-0081).
//!
//! Channel change is opened from Settings (not the `C` Attributes shortcut).
//! A pick sends `ChangeChannel`. While the network runtime reconnects with the
//! ticket, a "Changing channel" dialog covers the game (the loading screen);
//! open windows stay open. A refusal is shown with its reason.

use crate::ui_dialog::{DialogAction, DialogButton, MessageDialogRequest, MessageDialogResult};

pub(crate) const CHANNEL_PICKER_DIALOG_ID: u64 = 0xC4A7_0001;
pub(crate) const CHANNEL_TRANSFER_DIALOG_ID: u64 = 0xC4A7_0002;
pub(crate) const CHANNEL_REFUSED_DIALOG_ID: u64 = 0xC4A7_0003;
/// A dialog shows at most three buttons.
const MAX_PICKER_BUTTONS: usize = 3;
const DEFAULT_CHANNEL_COUNT: u32 = 1;

/// Channels offered by the picker: `PURGATORY_CLIENT_CHANNELS` (1..=99).
/// Default **1** so a single Hub/server process is not offered fake destinations
/// that the Director rejects as `UnknownChannel` (#145 / 13C).
pub(crate) fn channel_count_from_env() -> u32 {
    std::env::var("PURGATORY_CLIENT_CHANNELS")
        .ok()
        .and_then(|raw| raw.trim().parse::<u32>().ok())
        .filter(|n| purgatory_protocol::channel_id_valid(*n))
        .unwrap_or(DEFAULT_CHANNEL_COUNT)
}

/// Up to three channels other than the current one, lowest first.
pub(crate) fn picker_choices(current: Option<u32>, count: u32) -> Vec<u32> {
    (1..=count)
        .filter(|id| Some(*id) != current)
        .take(MAX_PICKER_BUTTONS)
        .collect()
}

pub(crate) fn picker_dialog(current: Option<u32>, count: u32) -> Option<MessageDialogRequest> {
    let choices = picker_choices(current, count);
    if choices.is_empty() {
        return None;
    }
    let body = match current {
        Some(id) => format!("You are on Channel {id}.\n\nMove to:"),
        None => "Move to:".to_string(),
    };
    Some(MessageDialogRequest {
        id: CHANNEL_PICKER_DIALOG_ID,
        title: "Change Channel".into(),
        body,
        buttons: choices
            .iter()
            .map(|id| {
                DialogButton::new(
                    format!("Channel {id}"),
                    DialogAction::Custom(u16::try_from(*id).unwrap_or(0)),
                )
            })
            .collect(),
        default_action: None,
        cancel_action: Some(DialogAction::Cancel),
        dismissible: true,
    })
}

/// The channel a picker result asks for.
pub(crate) fn picked_channel(result: MessageDialogResult) -> Option<u32> {
    match (result.id, result.action) {
        (CHANNEL_PICKER_DIALOG_ID, DialogAction::Custom(id)) if id > 0 => Some(u32::from(id)),
        _ => None,
    }
}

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
        CHANNEL_PICKER_DIALOG_ID | CHANNEL_TRANSFER_DIALOG_ID | CHANNEL_REFUSED_DIALOG_ID
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picker_offers_other_channels_and_returns_the_pick() {
        assert_eq!(picker_choices(Some(2), 3), [1, 3]);
        assert_eq!(picker_choices(None, 3), [1, 2, 3]);
        assert_eq!(picker_choices(Some(1), 9), [2, 3, 4]);
        assert!(
            picker_dialog(Some(1), 1).is_none(),
            "single-channel Hub: nowhere to go"
        );
        assert!(
            picker_dialog(Some(1), DEFAULT_CHANNEL_COUNT).is_none(),
            "default count must not invent destinations beyond a single Hub process"
        );
        let dialog = picker_dialog(Some(2), 3).unwrap();
        assert_eq!(dialog.buttons.len(), 2);
        assert_eq!(
            picked_channel(MessageDialogResult {
                id: CHANNEL_PICKER_DIALOG_ID,
                action: DialogAction::Custom(3)
            }),
            Some(3)
        );
        for other in [
            MessageDialogResult {
                id: CHANNEL_PICKER_DIALOG_ID,
                action: DialogAction::Cancel,
            },
            MessageDialogResult {
                id: CHANNEL_TRANSFER_DIALOG_ID,
                action: DialogAction::Custom(3),
            },
        ] {
            assert_eq!(picked_channel(other), None);
        }
    }

    #[test]
    fn default_channel_count_is_single_process_safe() {
        // Unset env in unit tests: default must be 1 (not 3).
        assert_eq!(DEFAULT_CHANNEL_COUNT, 1);
    }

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
}
