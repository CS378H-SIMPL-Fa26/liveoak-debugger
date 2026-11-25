//! The LiveOak type table in the compilation unit.

use std::collections::HashMap;

use gimli::{AttributeValue, DebuggingInformationEntry, Dwarf, Reader as _, UnitOffset, UnitRef};

use crate::elf::Reader;
use crate::unit;

/// A type DIE, by its offset in the LiveOak unit.
pub type TypeId = UnitOffset<usize>;

/// A field of a class, at its offset from the start of the object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub ty: TypeId,
    pub offset: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Type {
    Int,
    Bool,
    /// A pointer to an object.
    Reference,
    /// An object's storage: its own fields, after its parent's.
    Class {
        name: String,
        parent: Option<TypeId>,
        fields: Vec<Field>,
    },
}

/// The types the variables and fields refer to.
#[derive(Clone, Debug, Default)]
pub struct Types {
    types: HashMap<TypeId, Type>,
    classes: HashMap<String, TypeId>,
}

type Entry = DebuggingInformationEntry<Reader>;

pub(crate) fn type_ref(entry: &Entry) -> Option<TypeId> {
    match entry.attr_value(gimli::DW_AT_type) {
        Some(AttributeValue::UnitRef(offset)) => Some(offset),
        _ => None,
    }
}

pub(crate) fn name(unit: &UnitRef<'_, Reader>, entry: &Entry) -> gimli::Result<Option<String>> {
    entry
        .attr_value(gimli::DW_AT_name)
        .map(|attr| Ok(unit.attr_string(attr)?.to_string_lossy()?.into_owned()))
        .transpose()
}

fn byte_size(entry: &Entry) -> Option<u64> {
    entry
        .attr_value(gimli::DW_AT_byte_size)
        .and_then(|size| size.udata_value())
}

impl Types {
    pub fn read(dwarf: &Dwarf<Reader>) -> gimli::Result<Self> {
        let mut types = Self::default();
        let Some(unit) = unit::liveoak(dwarf)? else {
            return Ok(types);
        };
        let unit = unit.unit_ref(dwarf);
        let mut tree = unit.entries_tree(None)?;
        let mut children = tree.root()?.children();
        while let Some(child) = children.next()? {
            let entry = child.entry();
            let id = entry.offset();
            let ty = match entry.tag() {
                gimli::DW_TAG_base_type => {
                    match (entry.attr_value(gimli::DW_AT_encoding), byte_size(entry)) {
                        (Some(AttributeValue::Encoding(gimli::DW_ATE_signed)), Some(4)) => {
                            Type::Int
                        }
                        (Some(AttributeValue::Encoding(gimli::DW_ATE_boolean)), Some(1)) => {
                            Type::Bool
                        }
                        _ => continue,
                    }
                }
                gimli::DW_TAG_pointer_type if byte_size(entry) == Some(8) => Type::Reference,
                gimli::DW_TAG_class_type => {
                    let Some(name) = name(&unit, entry)? else {
                        continue;
                    };
                    let mut parent = None;
                    let mut fields = Vec::new();
                    let mut entries = child.children();
                    while let Some(member) = entries.next()? {
                        let entry = member.entry();
                        match entry.tag() {
                            gimli::DW_TAG_inheritance => parent = type_ref(entry),
                            gimli::DW_TAG_member => {
                                let offset = entry
                                    .attr_value(gimli::DW_AT_data_member_location)
                                    .and_then(|value| value.udata_value());
                                if let (Some(name), Some(ty), Some(offset)) =
                                    (self::name(&unit, entry)?, type_ref(entry), offset)
                                {
                                    fields.push(Field { name, ty, offset });
                                }
                            }
                            _ => {}
                        }
                    }
                    Type::Class {
                        name,
                        parent,
                        fields,
                    }
                }
                _ => continue,
            };
            types.insert(id, ty);
        }
        Ok(types)
    }

    pub fn insert(&mut self, id: TypeId, ty: Type) {
        if let Type::Class { name, .. } = &ty {
            self.classes.insert(name.clone(), id);
        }
        self.types.insert(id, ty);
    }

    pub fn get(&self, id: TypeId) -> Option<&Type> {
        self.types.get(&id)
    }

    /// The fields of the class named `class`, inherited ones first. The
    /// producer emits inherited fields at their original offsets.
    pub fn fields(&self, class: &str) -> Option<Vec<&Field>> {
        let mut id = *self.classes.get(class)?;
        let mut hierarchy = Vec::new();
        while let Some(Type::Class { parent, fields, .. }) = self.get(id) {
            if hierarchy.len() == self.classes.len() {
                return None;
            }
            hierarchy.push(fields);
            match parent {
                Some(parent) => id = *parent,
                None => return Some(hierarchy.into_iter().rev().flatten().collect()),
            }
        }
        None
    }
}
