//! The program-scope variables: the pre-bound `in`, `out` and `err`.

use gimli::UnitRef;

use super::elf::Reader;
use super::subprograms::Variable;

#[derive(Clone, Debug, Default)]
pub struct Globals {
    variables: Vec<Variable>,
}

impl Globals {
    pub fn read(unit: &UnitRef<'_, Reader>) -> gimli::Result<Self> {
        let mut variables = Vec::new();
        let mut tree = unit.entries_tree(None)?;
        let mut children = tree.root()?.children();
        while let Some(child) = children.next()? {
            if child.entry().tag() != gimli::DW_TAG_variable {
                continue;
            }
            if let Some(variable) = Variable::read(unit, child.entry())? {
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

/// For tests: globals without a compilation unit.
#[cfg(test)]
impl FromIterator<Variable> for Globals {
    fn from_iter<I: IntoIterator<Item = Variable>>(variables: I) -> Self {
        Self {
            variables: variables.into_iter().collect(),
        }
    }
}
