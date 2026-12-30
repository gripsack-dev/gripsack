//! Spec: docs/spec/deploy.md
//!
//! `Splice`: the block of a destination written or removed, and exchanged
//! into place.

use super::super::Layout;
use super::super::generation::Slot;
use super::super::observe::{self, Bits, block_digest};
use super::Interpreter;
use super::files::{publish_new, write_temporary};
use crate::port::{Fs, Name};
use crate::store::Sha256;
use crate::store::tree::Node;
use gripsack_kernel::DestId;
use gripsack_kernel::block::{self, Style};
use gripsack_kernel::converge::{Cut, Event};
use gripsack_kernel::deploy::Kept;
use std::io;

/// The comment that starts a marker line in a file of this name.
fn style(name: &Name) -> Style {
    let text = name.as_os_str().to_string_lossy();
    let extension = text.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    let prefix: &[u8] = match extension {
        "vim" => b"\"",
        "lua" | "sql" | "hs" => b"--",
        "c" | "h" | "cc" | "cpp" | "js" | "ts" | "rs" | "go" | "java" | "kt" | "swift"
        | "jsonc" => b"//",
        "el" | "ini" => b";",
        _ if text.ends_with("vimrc") => b"\"",
        _ => b"#",
    };
    Style {
        prefix: prefix.to_vec(),
        html: false,
    }
}

/// The content of `to`'s block.
fn payload<F: Fs>(fs: &F, layout: &Layout<F::Dir>, slot: &Slot) -> io::Result<Vec<u8>> {
    let source = slot
        .source
        .as_deref()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "a block without content"))?;
    let path = layout.path.join(source);
    let mut reached = crate::workspace::reach(
        fs,
        path.parent()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?,
    )?;
    let dir = reached
        .dirs
        .pop()
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    let name = Name::new(
        path.file_name()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?,
    )?;
    fs.read(&dir, &name)
}

impl<F: Fs> Interpreter<'_, '_, F> {
    pub(super) fn splice(&self, dest: DestId, cut: Cut) -> io::Result<Event> {
        let turn = self.turn(dest)?;
        let place = turn.place.clone();
        let to = turn.to;
        let (dir, bits) = match cut {
            Cut::Upsert => self.places.ensure(self.fs, self.turn(dest)?)?,
            Cut::Remove => match self.places.directory(self.fs, turn)? {
                Some(found) => found,
                None => return Ok(Event::Missing),
            },
        };
        let style = style(&place.name);
        let payload = match (cut, to) {
            (Cut::Upsert, Some(slot)) => Some(payload(self.fs, self.layout, slot)?),
            (Cut::Upsert, None) => {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "no entry"));
            }
            (Cut::Remove, _) => None,
        };
        let upsert = |text: &[u8], perm: u16| -> io::Result<Vec<u8>> {
            let payload = payload.as_deref().unwrap_or_default();
            block::upsert(
                text,
                observe::OWNER,
                &style,
                &super::generation::digest(&block_digest(payload)),
                u32::from(perm),
                payload,
            )
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "the block cannot be placed"))
        };
        let read = match self.fs.open_file_with_metadata(&dir, &place.name) {
            Ok((file, meta)) => Some((self.fs.read_file(&file)?, meta)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        self.places.wrote(&place.parent, &dir);
        let Some((text, meta)) = read else {
            return match cut {
                Cut::Remove => Ok(Event::Missing),
                Cut::Upsert => {
                    let bytes = upsert(b"", 0o644)?;
                    write_temporary(self.fs, &dir, &place, &bytes, 0o644)?;
                    publish_new(self.fs, &dir, &place)
                }
            };
        };
        let (executable, perm) = match bits {
            Bits::Kept => (
                meta.permissions.bits() & 0o111 != 0,
                u16::try_from(meta.permissions.bits() & 0o7777).unwrap_or(0o644),
            ),
            Bits::Entry { exec, private } => (exec, gripsack_kernel::deploy::bits(exec, private)),
        };
        let written = match cut {
            Cut::Upsert => upsert(&text, perm)?,
            Cut::Remove => block::remove(&text, observe::OWNER)
                .map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "the block cannot be placed")
                })?
                .unwrap_or_else(|| text.clone()),
        };
        let kept = |bytes: &[u8]| Kept {
            object: super::generation::digest(&observe::one(
                &place.name,
                Node::File {
                    executable,
                    content: Sha256::of(bytes),
                },
            )),
            perm,
        };
        let (read, wrote) = (kept(&text), kept(&written));
        self.spliced.set(Some(write_temporary(
            self.fs, &dir, &place, &written, perm,
        )?));
        match self.fs.exchange(&dir, &place.temporary, &dir, &place.name) {
            Ok(()) => Ok(Event::Spliced {
                read,
                wrote,
                out: self.out(&dir, &place, bits)?,
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Event::Missing),
            Err(error) => Err(error),
        }
    }
}
