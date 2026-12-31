//! Spec: docs/spec/manifest.md
//!
//! The one grammar of a value (#942): a string, a path under the home
//! directory or a path inside a tool's tree ([`ValueAtom`]), which a
//! launcher's argument and a variable share, and what a layer says of a
//! variable ([`EnvExpr`]), folded over the layers by the kernel.

use crate::diag::Spanned;
use crate::names::{Destination, Glob, ToolName};
use gripsack_kernel::env_expr::{self, EnvExpr as Fold};

/// One value of the file. `T` names a place inside a tool's tree and `H` one
/// under the home directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValueAtom<T, H> {
    /// A string, used as written.
    Literal(String),
    /// `"~/REL"` of a variable, `{ home = "REL" }`: what follows `~/`.
    Home(H),
    /// `{ tool = "NAME", path = "…" }`.
    Tool(T),
}

/// `{ tool = "NAME" [, path = "GLOB"] }`: a tool's tree or the one entry of
/// it that the glob matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolEntry {
    /// The tool whose tree is named.
    pub tool: Spanned<ToolName>,
    /// The path or the glob inside the tree; `None` is the whole tree.
    pub path: Option<Glob>,
}

/// One element of a variable's value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvAtom {
    /// A string or a path.
    Value(ValueAtom<ToolEntry, String>),
    /// `{ dest = "~/…" | "/…" }` of a hook's variable: a deployed destination.
    Destination(Spanned<Destination>),
    /// `{ caller = true }`: the value the variable has where the command is
    /// started. Without one, the element is left out.
    Caller,
}

/// What a layer says of a variable, or what all layers together do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvExpr {
    /// `"…"` or one table: the value, whatever was there.
    Value(EnvAtom),
    /// `[…]`: a colon-joined list, whatever was there. Never empty.
    List(Vec<EnvAtom>),
    /// `{ prepend = […], append = […] }`: what was there, between these.
    Extend {
        /// Before it, in this order.
        prepend: Vec<EnvAtom>,
        /// After it, in this order.
        append: Vec<EnvAtom>,
    },
    /// `{ unset = true }`: no variable.
    Unset,
}

impl EnvAtom {
    /// What the atom says, without where it is written.
    fn words(&self) -> (u8, &str, Option<&str>) {
        match self {
            EnvAtom::Value(ValueAtom::Literal(text)) => (0, text, None),
            EnvAtom::Value(ValueAtom::Home(rest)) => (1, rest, None),
            EnvAtom::Value(ValueAtom::Tool(entry)) => (
                2,
                entry.tool.value.as_str(),
                entry.path.as_ref().map(Glob::as_str),
            ),
            EnvAtom::Destination(destination) => (3, destination.value.as_str(), None),
            EnvAtom::Caller => (4, "", None),
        }
    }

    /// The members of a value that is one string: what its colons separate.
    /// An empty string has none.
    fn members(&self) -> Vec<EnvAtom> {
        let literal = |text: &str| EnvAtom::Value(ValueAtom::Literal(text.to_owned()));
        match self {
            EnvAtom::Value(ValueAtom::Literal(text)) if text.is_empty() => Vec::new(),
            EnvAtom::Value(ValueAtom::Literal(text)) => text.split(':').map(literal).collect(),
            EnvAtom::Value(ValueAtom::Home(rest)) => {
                let mut parts = rest.split(':');
                let first = parts.next().unwrap_or_default().to_owned();
                std::iter::once(EnvAtom::Value(ValueAtom::Home(first)))
                    .chain(parts.map(literal))
                    .collect()
            }
            EnvAtom::Value(ValueAtom::Tool(_)) | EnvAtom::Destination(_) | EnvAtom::Caller => {
                vec![self.clone()]
            }
        }
    }
}

impl EnvExpr {
    /// Every atom, as written.
    pub fn atoms(&self) -> impl Iterator<Item = &EnvAtom> {
        let (first, second): (&[EnvAtom], &[EnvAtom]) = match self {
            EnvExpr::Value(atom) => (std::slice::from_ref(atom), &[]),
            EnvExpr::List(atoms) => (atoms, &[]),
            EnvExpr::Extend { prepend, append } => (prepend, append),
            EnvExpr::Unset => (&[], &[]),
        };
        first.iter().chain(second)
    }

    /// Every tool reference in it.
    pub fn tools(&self) -> impl Iterator<Item = &ToolEntry> {
        self.atoms().filter_map(|atom| match atom {
            EnvAtom::Value(ValueAtom::Tool(entry)) => Some(entry),
            EnvAtom::Value(ValueAtom::Literal(_) | ValueAtom::Home(_))
            | EnvAtom::Destination(_)
            | EnvAtom::Caller => None,
        })
    }

    /// Whether the value the variable has outside is a part of it.
    pub fn keeps_the_callers(&self) -> bool {
        match self {
            EnvExpr::Extend { .. } => true,
            EnvExpr::Value(_) | EnvExpr::List(_) | EnvExpr::Unset => {
                self.atoms().any(|atom| matches!(atom, EnvAtom::Caller))
            }
        }
    }

    /// Whether both say the same, wherever they are written.
    pub fn same(&self, other: &Self) -> bool {
        let kind = |expr: &Self| match expr {
            EnvExpr::Value(_) => (0, 0),
            EnvExpr::List(_) => (1, 0),
            EnvExpr::Extend { prepend, .. } => (2, prepend.len()),
            EnvExpr::Unset => (3, 0),
        };
        kind(self) == kind(other)
            && self
                .atoms()
                .map(EnvAtom::words)
                .eq(other.atoms().map(EnvAtom::words))
    }
}

/// The atoms of the layers, numbered for the kernel. A `whole` atom is a
/// value of its own, not a member of a list.
#[derive(Default)]
struct Atoms(Vec<(EnvAtom, bool)>);

impl Atoms {
    fn number(&mut self, atom: &EnvAtom, whole: bool) -> Vec<u32> {
        let id = u32::try_from(self.0.len());
        self.0.push((atom.clone(), whole));
        id.into_iter().collect()
    }

    fn numbers(&mut self, atoms: &[EnvAtom]) -> Vec<u32> {
        atoms
            .iter()
            .flat_map(|atom| self.number(atom, false))
            .collect()
    }

    fn lay(&mut self, expr: &EnvExpr) -> Fold {
        match expr {
            EnvExpr::Value(atom) => Fold::Set(self.number(atom, true)),
            EnvExpr::List(atoms) => Fold::Set(self.numbers(atoms)),
            EnvExpr::Extend { prepend, append } => Fold::Extend {
                prepend: self.numbers(prepend),
                append: self.numbers(append),
            },
            EnvExpr::Unset => Fold::Unset,
        }
    }

    fn get(&self, id: u32) -> Option<&(EnvAtom, bool)> {
        self.0.get(usize::try_from(id).ok()?)
    }

    /// The members the numbers stand for.
    fn list(&self, ids: &[u32]) -> Vec<EnvAtom> {
        ids.iter()
            .filter_map(|id| self.get(*id))
            .flat_map(|(atom, whole)| {
                if *whole {
                    atom.members()
                } else {
                    vec![atom.clone()]
                }
            })
            .collect()
    }

    /// A list around the caller's value is an extension of it.
    fn set(&self, ids: &[u32]) -> EnvExpr {
        if let [id] = ids
            && let Some((atom, true)) = self.get(*id)
            && !matches!(atom, EnvAtom::Caller)
        {
            return EnvExpr::Value(atom.clone());
        }
        let mut prepend = self.list(ids);
        match prepend.iter().position(|atom| *atom == EnvAtom::Caller) {
            Some(at) => {
                let append = prepend.split_off(at).into_iter().skip(1).collect();
                EnvExpr::Extend { prepend, append }
            }
            None => EnvExpr::List(prepend),
        }
    }
}

/// What the layers make of one variable, first to last, as
/// `env_expr::compose_env` composes them; `None` in `layers` is a removal,
/// which leaves the caller's value. The answer is `None` when that is all
/// that is left: the environment does not have the variable.
pub fn fold<'a>(layers: impl IntoIterator<Item = Option<&'a EnvExpr>>) -> Option<EnvExpr> {
    let mut atoms = Atoms::default();
    let laid: Vec<Fold> = layers
        .into_iter()
        .map(|layer| match layer {
            Some(expr) => atoms.lay(expr),
            None => Fold::Set(atoms.number(&EnvAtom::Caller, true)),
        })
        .collect();
    let folded = match env_expr::compose_env(&laid) {
        Fold::Set(ids) => atoms.set(&ids),
        Fold::Extend { prepend, append } => EnvExpr::Extend {
            prepend: atoms.list(&prepend),
            append: atoms.list(&append),
        },
        Fold::Unset => EnvExpr::Unset,
    };
    let says_nothing = folded.keeps_the_callers() && folded.atoms().next().is_none();
    (!says_nothing).then_some(folded)
}
