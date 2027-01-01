//! Spec: docs/spec/deploy.md
//!
//! The commands that move an object into or out of a destination.

use super::super::observe::{self, Bits, Place};
use super::super::{Restored, Warning};
use super::files::{check_then_rename, fill as fill_temporary, publish_new};
use super::{Interpreter, exists};
use crate::port::Fs;
use gripsack_kernel::DestId;
use gripsack_kernel::converge::{Event, Fill};
use gripsack_kernel::deploy::Live;
use std::io;

impl<F: Fs> Interpreter<'_, '_, F> {
    pub(super) fn create(&self, dest: DestId, fill: Fill) -> io::Result<Event> {
        let turn = self.turn(dest)?;
        let restoring = turn.to.is_none() && !turn.let_go;
        let destination = turn.destination().to_owned();
        let parent = turn.place.parent.clone();
        let place = turn.place.clone();
        let (dir, _) = self.places.ensure(self.fs, self.turn(dest)?)?;
        let kind = fill_temporary(self.fs, self.home, &dir, &place, fill)?;
        self.places.wrote(&parent, &dir);
        let event = publish_new(self.fs, &dir, &place)?;
        if restoring
            && matches!(event, Event::Created)
            && let Some(kind) = kind
        {
            self.report
                .borrow_mut()
                .restored
                .push(Restored { destination, kind });
        }
        Ok(event)
    }

    /// What came out, now in the temporary.
    pub(super) fn out(&self, dir: &F::Dir, place: &Place, bits: Bits) -> io::Result<Live> {
        let live = observe::came_out(self.fs, dir, place, bits)?;
        self.directory_return.set(matches!(live, Live::Other));
        Ok(live)
    }

    pub(super) fn exchange(&self, dest: DestId, fill: Fill) -> io::Result<Event> {
        let turn = self.turn(dest)?;
        let restoring = turn.to.is_none() && !turn.let_go;
        let place = turn.place.clone();
        let destination = turn.destination().to_owned();
        let Some((dir, bits)) = self.places.directory(self.fs, turn)? else {
            return Ok(Event::Missing);
        };
        let kind = fill_temporary(self.fs, self.home, &dir, &place, fill)?;
        self.places.wrote(&place.parent, &dir);
        let event = match self.fs.exchange(&dir, &place.temporary, &dir, &place.name) {
            Ok(()) => Event::Exchanged(self.out(&dir, &place, bits)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Event::Missing,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
                ) =>
            {
                self.report.borrow_mut().warnings.push(Warning::NoExchange {
                    destination: destination.clone(),
                });
                check_then_rename(self.fs, &dir, &place, bits, &self.directory_return)?
            }
            Err(error) => return Err(error),
        };
        if restoring
            && matches!(event, Event::Exchanged(_))
            && let Some(kind) = kind
        {
            self.report
                .borrow_mut()
                .restored
                .push(Restored { destination, kind });
        }
        Ok(event)
    }

    pub(super) fn withdraw(&self, dest: DestId) -> io::Result<Event> {
        let turn = self.turn(dest)?;
        let place = turn.place.clone();
        let Some((dir, bits)) = self.places.directory(self.fs, turn)? else {
            return Ok(Event::Missing);
        };
        self.places.wrote(&place.parent, &dir);
        match self
            .fs
            .rename_noreplace(&dir, &place.name, &dir, &place.temporary)
        {
            Ok(()) => Ok(Event::Withdrawn(self.out(&dir, &place, bits)?)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Event::Missing),
            Err(error) => Err(error),
        }
    }

    pub(super) fn revert(&self, dest: DestId) -> io::Result<Event> {
        let turn = self.turn(dest)?;
        let place = turn.place.clone();
        let Some((dir, bits)) = self.places.directory(self.fs, turn)? else {
            return Ok(Event::Missing);
        };
        match self.fs.exchange(&dir, &place.temporary, &dir, &place.name) {
            Ok(()) => {
                let ours = observe::identity(self.fs, &dir, &place.temporary)
                    .ok()
                    .is_some_and(|found| Some(found) == self.spliced.get());
                Ok(Event::Reverted {
                    out: self.out(&dir, &place, bits)?,
                    ours,
                })
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Event::Missing),
            Err(error) => Err(error),
        }
    }

    pub(super) fn discard(&self, dest: DestId) -> io::Result<Event> {
        let turn = self.turn(dest)?;
        let place = turn.place.clone();
        if let Some((dir, _)) = self.places.directory(self.fs, turn)? {
            exists(self.fs.unlink(&dir, &place.temporary))?;
            self.places.wrote(&place.parent, &dir);
        }
        Ok(Event::Done)
    }
}
