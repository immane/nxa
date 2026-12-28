//! Private, versioned host channel. Worker v2 remains inside the workload.
use crate::allocation::ProjectMount;
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;

mod backend;
#[cfg(feature = "companion-client")]
mod client;
#[cfg(feature = "companion-client")]
pub(crate) mod remote;

/// Entry point for the standalone trusted backend, never a host mode.
pub fn serve() -> io::Result<()> {
    backend::serve()
}

const VERSION: u16 = 1;
const CAPABILITY: &str = "container.lifecycle-v1";
const MAX_PENDING: usize = 16;
// Normalized JSON arguments may expand again when encoded as a string.
const FRAME_LIMIT: usize = 2 * nxa_core::Limits::MAX_ARG_ASSEMBLY_BYTES + 65536;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
enum Request {
    Hello {
        version: u16,
        capability: String,
    },
    Resolve {
        reference: String,
    },
    Open {
        root: PathBuf,
        gateway: String,
        workload: String,
        projects: Vec<ProjectMount>,
        read_only: bool,
        network: bool,
        list_entry_limit: usize,
        search_file_bytes: u64,
    },
    Call {
        slot: u64,
        tool: String,
        args: String,
        output_limit: usize,
        timeout_ms: u64,
    },
    Cancel {
        target: u64,
    },
    Close {
        slot: u64,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
enum Reply {
    Ready {
        version: u16,
        capability: String,
    },
    Resolved {
        image: String,
    },
    Opened {
        slot: u64,
    },
    Outcome {
        status: String,
        effect: String,
        evidence: String,
        content: String,
        truncated: bool,
        unavailable: bool,
    },
    Closed,
    Refused,
}

fn read_frame<T: serde::de::DeserializeOwned>(reader: &mut impl BufRead) -> io::Result<T> {
    let mut bytes = Vec::new();
    reader
        .take(FRAME_LIMIT as u64)
        .read_until(b'\n', &mut bytes)?;
    if bytes.is_empty() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if bytes.pop() != Some(b'\n') {
        return Err(io::ErrorKind::InvalidData.into());
    }
    serde_json::from_slice(&bytes).map_err(|_| io::ErrorKind::InvalidData.into())
}

fn write_frame(value: &impl Serialize, writer: &mut impl Write) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(value)?;
    if bytes.len() >= FRAME_LIMIT {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    bytes.push(b'\n');
    writer.write_all(&bytes)?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_unframed_oversized_and_ambiguous_messages() {
        for mut input in [
            &b"[1,\"closed\"]"[..],
            b"[1,{\"opened\":{\"slot\":1,\"slot\":2}}]\n",
            b"[1,{\"opened\":{\"slot\":1,\"extra\":false}}]\n",
            b"[1,\"closed\"] [2,\"closed\"]\n",
        ] {
            assert!(read_frame::<(u64, Reply)>(&mut input).is_err());
        }
        let bytes = vec![b' '; FRAME_LIMIT + 1];
        let mut input = bytes.as_slice();
        assert!(read_frame::<(u64, Reply)>(&mut input).is_err());
        assert_eq!(input.len(), 1);
    }
}
