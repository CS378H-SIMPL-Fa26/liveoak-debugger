//! The program-scope variables: the pre-bound `in`, `out` and `err`.

use gimli::Dwarf;

use crate::elf::Reader;
use crate::subprograms::Variable;
use crate::unit;

#[derive(Clone, Debug, Default)]
pub struct Globals {
    variables: Vec<Variable>,
}

impl Globals {
    pub fn read(dwarf: &Dwarf<Reader>) -> gimli::Result<Self> {
        let mut variables = Vec::new();
        let Some(unit) = unit::liveoak(dwarf)? else {
            return Ok(Self { variables });
        };
        let unit = unit.unit_ref(dwarf);
        let mut tree = unit.entries_tree(None)?;
        let mut children = tree.root()?.children();
        while let Some(child) = children.next()? {
            if child.entry().tag() != gimli::DW_TAG_variable {
                continue;
            }
            if let Some(variable) = Variable::read(&unit, child.entry())? {
                variables.push(variable);
            }
        }
        Ok(Self { variables })
    }

    /// The global named `name`.
    pub fn named(&self, name: &str) -> Option<&Variable> {
        self.variables.iter().find(|variable| variable.name == name)
    }
}

impl FromIterator<Variable> for Globals {
    fn from_iter<I: IntoIterator<Item = Variable>>(variables: I) -> Self {
        Self {
            variables: variables.into_iter().collect(),
        }
    }
}
