//! Player channel change (protocol v37, ADR-0081).
//!
//! A channel is one server process. `ChangeChannel` asks the current channel
//! to move the player; the reply is either `TransferTo` (reconnect to the
//! target with the ticket as the `Hello` credential) or
//! `ChangeChannelRejected`. No gameplay or persistence state crosses this
//! boundary; the ticket is opaque to the client.
use crate::message::{read_bounded_string, read_u32, write_bounded_string};
use crate::{CodecError, MAX_LABEL_BYTES};

pub(crate) const TAG_CHANGE_CHANNEL: u8 = 50;
pub(crate) const TAG_TRANSFER_TO: u8 = 51;
pub(crate) const TAG_CHANGE_CHANNEL_REJECTED: u8 = 52;

/// Highest player channel id. Channel ids are 1-based.
pub const MAX_CHANNEL_ID: u32 = 99;
/// Largest channel ticket on the wire. Matches the session token limit.
pub const MAX_TRANSFER_TICKET_BYTES: usize = crate::MAX_SESSION_TOKEN_BYTES;

/// True for a player channel id the wire accepts (1..=[`MAX_CHANNEL_ID`]).
#[must_use]
pub const fn channel_id_valid(channel: u32) -> bool {
    channel >= 1 && channel <= MAX_CHANNEL_ID
}

/// Client request to move to another channel. Wire: tag, `u32` LE channel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChangeChannel {
    pub channel: u32,
}

/// Server answer: reconnect to `address` (TLS name `server_name`) and send
/// `ticket` as the `Hello` credential. The current connection closes after
/// this message.
///
/// Wire: tag, `u32` LE channel, bounded string address, bounded string
/// server name, `u16` LE ticket length (1..=[`MAX_TRANSFER_TICKET_BYTES`]),
/// ASCII ticket bytes.
#[derive(Clone, Eq, PartialEq)]
pub struct TransferTo {
    pub channel: u32,
    pub address: String,
    pub server_name: String,
    pub ticket: Vec<u8>,
}

/// A ticket is a bearer credential and is never printed.
impl std::fmt::Debug for TransferTo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TransferTo")
            .field("channel", &self.channel)
            .field("address", &self.address)
            .field("server_name", &self.server_name)
            .field("ticket", &format_args!("<{} bytes>", self.ticket.len()))
            .finish()
    }
}

/// Why a channel change was refused. The player stays where they are.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum ChangeChannelRejection {
    /// Too soon after entering or after the last attempt.
    Cooldown = 1,
    /// The player is already on that channel.
    SameChannel = 2,
    /// No such channel.
    UnknownChannel = 3,
    /// The channel is not running.
    ChannelDown = 4,
    /// The channel is at its player cap.
    ChannelFull = 5,
    /// The character is busy (dead, in a dialogue, a durable action pending,
    /// or a private instance).
    Busy = 6,
    /// The World Director could not be reached.
    DirectorUnavailable = 7,
    /// The character could not be saved; nothing moved.
    StorageFailure = 8,
    /// Channel change is not available on this server.
    Unavailable = 9,
}

impl ChangeChannelRejection {
    #[must_use]
    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::Cooldown),
            2 => Some(Self::SameChannel),
            3 => Some(Self::UnknownChannel),
            4 => Some(Self::ChannelDown),
            5 => Some(Self::ChannelFull),
            6 => Some(Self::Busy),
            7 => Some(Self::DirectorUnavailable),
            8 => Some(Self::StorageFailure),
            9 => Some(Self::Unavailable),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cooldown => "cooldown",
            Self::SameChannel => "same channel",
            Self::UnknownChannel => "unknown channel",
            Self::ChannelDown => "channel down",
            Self::ChannelFull => "channel full",
            Self::Busy => "busy",
            Self::DirectorUnavailable => "director unavailable",
            Self::StorageFailure => "storage failure",
            Self::Unavailable => "unavailable",
        }
    }
}

pub(crate) fn encode_change_channel(request: ChangeChannel) -> Result<Vec<u8>, CodecError> {
    if !channel_id_valid(request.channel) {
        return Err(CodecError::InvalidValue);
    }
    let mut out = Vec::with_capacity(5);
    out.push(TAG_CHANGE_CHANNEL);
    out.extend_from_slice(&request.channel.to_le_bytes());
    Ok(out)
}

pub(crate) fn decode_change_channel(rest: &[u8]) -> Result<ChangeChannel, CodecError> {
    let (channel, rest) = read_u32(rest)?;
    if !rest.is_empty() {
        return Err(CodecError::TrailingBytes);
    }
    if !channel_id_valid(channel) {
        return Err(CodecError::InvalidValue);
    }
    Ok(ChangeChannel { channel })
}

fn transfer_fields_valid(transfer: &TransferTo) -> bool {
    channel_id_valid(transfer.channel)
        && !transfer.address.is_empty()
        && transfer.address.len() <= MAX_LABEL_BYTES
        && !transfer.server_name.is_empty()
        && transfer.server_name.len() <= MAX_LABEL_BYTES
        && !transfer.ticket.is_empty()
        && transfer.ticket.len() <= MAX_TRANSFER_TICKET_BYTES
        && transfer.ticket.is_ascii()
}

pub(crate) fn encode_transfer_to(transfer: &TransferTo) -> Result<Vec<u8>, CodecError> {
    if !transfer_fields_valid(transfer) {
        return Err(CodecError::InvalidValue);
    }
    let len = u16::try_from(transfer.ticket.len()).map_err(|_| CodecError::InvalidValue)?;
    let mut out = Vec::with_capacity(
        1 + 4 + 2 + transfer.address.len() + transfer.server_name.len() + 2 + transfer.ticket.len(),
    );
    out.push(TAG_TRANSFER_TO);
    out.extend_from_slice(&transfer.channel.to_le_bytes());
    write_bounded_string(&mut out, &transfer.address)?;
    write_bounded_string(&mut out, &transfer.server_name)?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&transfer.ticket);
    Ok(out)
}

pub(crate) fn decode_transfer_to(rest: &[u8]) -> Result<TransferTo, CodecError> {
    let (channel, rest) = read_u32(rest)?;
    let (address, rest) = read_bounded_string(rest)?;
    let (server_name, rest) = read_bounded_string(rest)?;
    if rest.len() < 2 {
        return Err(CodecError::Truncated);
    }
    let len = usize::from(u16::from_le_bytes([rest[0], rest[1]]));
    let rest = &rest[2..];
    if len == 0 || len > MAX_TRANSFER_TICKET_BYTES {
        return Err(CodecError::InvalidValue);
    }
    if rest.len() < len {
        return Err(CodecError::Truncated);
    }
    if rest.len() > len {
        return Err(CodecError::TrailingBytes);
    }
    let transfer = TransferTo {
        channel,
        address,
        server_name,
        ticket: rest.to_vec(),
    };
    if !transfer_fields_valid(&transfer) {
        return Err(CodecError::InvalidValue);
    }
    Ok(transfer)
}

pub(crate) fn decode_rejection(rest: &[u8]) -> Result<ChangeChannelRejection, CodecError> {
    if rest.len() != 1 {
        return Err(CodecError::InvalidValue);
    }
    ChangeChannelRejection::from_u8(rest[0]).ok_or(CodecError::UnknownDiscriminant(rest[0]))
}
