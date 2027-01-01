//! Spec: docs/spec/deploy.md
//!
//! `Splice`: the block or the keys of a destination written or removed, and
//! exchanged into place.

use super::super::Layout;
use super::super::generation::Slot;
use super::super::observe::{self, Bits, block_digest};
use super::files::{publish_new, write_temporary};
use super::patch::patched;
use super::{Interpreter, Turn};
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

/// What of a file is Gripsack's, and what this splice makes of it.
enum Part<'t, 'g> {
    /// The lines between the markers.
    Block { style: Style, payload: Vec<u8> },
    /// No lines, and no markers.
    Cut,
    /// The lines, without the markers.
    Bare,
    /// Some keys.
    Keys(&'t Turn<'g>),
}

impl<'t, 'g> Part<'t, 'g> {
    fn of<F: Fs>(it: &Interpreter<'_, 'g, F>, turn: &'t Turn<'g>, cut: Cut) -> io::Result<Self> {
        if turn.slot().is_some_and(|slot| slot.keys.is_some()) {
            return Ok(Part::Keys(turn));
        }
        match (cut, turn.to) {
            (Cut::Remove, _) if turn.let_go => Ok(Part::Bare),
            (Cut::Remove, _) => Ok(Part::Cut),
            (Cut::Upsert, Some(slot)) => Ok(Part::Block {
                style: style(&turn.place.name),
                payload: payload(it.fs, it.layout, slot)?,
            }),
            (Cut::Upsert, None) => Err(io::Error::new(io::ErrorKind::InvalidData, "no entry")),
        }
    }

    /// The file after the splice; `None` when it is not what was observed.
    fn written(&self, text: Option<&[u8]>, perm: u16) -> io::Result<Option<Vec<u8>>> {
        match self {
            Part::Block { style, payload } => block::upsert(
                text.unwrap_or_default(),
                observe::OWNER,
                style,
                &super::generation::digest(&block_digest(payload)),
                u32::from(perm),
                payload,
            )
            .map(Some),
            Part::Cut => {
                let text = text.unwrap_or_default();
                block::remove(text, observe::OWNER)
                    .map(|cut| Some(cut.unwrap_or_else(|| text.to_vec())))
            }
            Part::Bare => {
                let text = text.unwrap_or_default();
                block::strip(text, observe::OWNER)
                    .map(|bare| Some(bare.unwrap_or_else(|| text.to_vec())))
            }
            Part::Keys(turn) => return Ok(patched(turn, text)),
        }
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "the block cannot be placed"))
    }
}

impl<F: Fs> Interpreter<'_, '_, F> {
    pub(super) fn splice(&self, dest: DestId, cut: Cut) -> io::Result<Event> {
        let turn = self.turn(dest)?;
        let place = turn.place.clone();
        let (dir, bits) = match cut {
            Cut::Upsert => self.places.ensure(self.fs, self.turn(dest)?)?,
            Cut::Remove => match self.places.directory(self.fs, turn)? {
                Some(found) => found,
                None => return Ok(Event::Missing),
            },
        };
        let part = Part::of(self, turn, cut)?;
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
                    let Some(bytes) = part.written(None, 0o644)? else {
                        return Ok(Event::Missing);
                    };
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
        let Some(written) = part.written(Some(&text), perm)? else {
            // It holds what was not there when it was observed.
            return Ok(Event::Missing);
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
