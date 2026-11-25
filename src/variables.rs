//! Source variables and types in the LiveOak compilation unit.

use std::collections::HashMap;

use gimli::{
    AttributeValue, DebuggingInformationEntry, Dwarf, Operation, Reader as _, UnitOffset, UnitRef,
};

use crate::elf::Reader;
use crate::unit;

pub(crate) type TypeId = UnitOffset<usize>;

#[derive(Clone, Debug)]
pub(crate) struct Variable {
    pub name: String,
    pub parameter: bool,
    pub artificial: bool,
    pub ty: Option<TypeId>,
    pub frame_offset: Option<i64>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct FunctionVariables {
    pub frame_base_is_cfa: bool,
    pub variables: Vec<Variable>,
}

#[derive(Clone, Debug)]
pub(crate) struct Field {
    pub name: String,
    pub ty: TypeId,
    pub offset: u64,
}

#[derive(Clone, Debug)]
pub(crate) enum Type {
    Int,
    Bool,
    Reference,
    Class {
        parent: Option<TypeId>,
        fields: Vec<Field>,
    },
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Variables {
    functions: HashMap<u64, FunctionVariables>,
    types: HashMap<TypeId, Type>,
    classes: HashMap<String, TypeId>,
}

type Entry = DebuggingInformationEntry<Reader>;

fn type_ref(entry: &Entry) -> Option<TypeId> {
    match entry.attr_value(gimli::DW_AT_type) {
        Some(AttributeValue::UnitRef(offset)) => Some(offset),
        _ => None,
    }
}

fn name(unit: &UnitRef<'_, Reader>, entry: &Entry) -> gimli::Result<Option<String>> {
    entry
        .attr_value(gimli::DW_AT_name)
        .map(|attr| Ok(unit.attr_string(attr)?.to_string_lossy()?.into_owned()))
        .transpose()
}

fn single_op(
    unit: &UnitRef<'_, Reader>,
    entry: &Entry,
    attr: gimli::DwAt,
) -> gimli::Result<Option<Operation<Reader>>> {
    let Some(AttributeValue::Exprloc(expr)) = entry.attr_value(attr) else {
        return Ok(None);
    };
    let mut ops = expr.operations(unit.encoding());
    let op = ops.next()?;
    if ops.next()?.is_some() {
        return Ok(None);
    }
    Ok(op)
}

impl Variables {
    pub fn read(dwarf: &Dwarf<Reader>) -> gimli::Result<Self> {
        let mut result = Self::default();
        let Some(unit) = unit::liveoak(dwarf)? else {
            return Ok(result);
        };
        let unit = unit.unit_ref(dwarf);
        let mut tree = unit.entries_tree(None)?;
        let mut children = tree.root()?.children();
        while let Some(child) = children.next()? {
            let entry = child.entry();
            let id = entry.offset();
            match entry.tag() {
                gimli::DW_TAG_subprogram => {
                    let Some(low_pc) = entry.attr_value(gimli::DW_AT_low_pc) else {
                        continue;
                    };
                    let Some(address) = unit.attr_address(low_pc)? else {
                        continue;
                    };
                    let frame_base_is_cfa = matches!(
                        single_op(&unit, entry, gimli::DW_AT_frame_base)?,
                        Some(Operation::CallFrameCFA)
                    );
                    let mut variables = Vec::new();
                    let mut entries = child.children();
                    while let Some(var) = entries.next()? {
                        let entry = var.entry();
                        let parameter = match entry.tag() {
                            gimli::DW_TAG_formal_parameter => true,
                            gimli::DW_TAG_variable => false,
                            _ => continue,
                        };
                        let Some(name) = name(&unit, entry)? else {
                            continue;
                        };
                        let frame_offset = match single_op(&unit, entry, gimli::DW_AT_location)? {
                            Some(Operation::FrameOffset { offset }) => Some(offset),
                            _ => None,
                        };
                        variables.push(Variable {
                            name,
                            parameter,
                            artificial: matches!(
                                entry.attr_value(gimli::DW_AT_artificial),
                                Some(AttributeValue::Flag(true))
                            ),
                            ty: type_ref(entry),
                            frame_offset,
                        });
                    }
                    result.functions.insert(
                        address,
                        FunctionVariables {
                            frame_base_is_cfa,
                            variables,
                        },
                    );
                }
                gimli::DW_TAG_base_type => {
                    let encoding = entry.attr_value(gimli::DW_AT_encoding);
                    let size = entry
                        .attr_value(gimli::DW_AT_byte_size)
                        .and_then(|size| size.udata_value());
                    let ty = match (encoding, size) {
                        (Some(AttributeValue::Encoding(gimli::DW_ATE_signed)), Some(4)) => {
                            Type::Int
                        }
                        (Some(AttributeValue::Encoding(gimli::DW_ATE_boolean)), Some(1)) => {
                            Type::Bool
                        }
                        _ => continue,
                    };
                    result.types.insert(id, ty);
                }
                gimli::DW_TAG_pointer_type => {
                    if entry
                        .attr_value(gimli::DW_AT_byte_size)
                        .and_then(|size| size.udata_value())
                        == Some(8)
                    {
                        result.types.insert(id, Type::Reference);
                    }
                }
                gimli::DW_TAG_class_type => {
                    let Some(class) = name(&unit, entry)? else {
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
                                    (name(&unit, entry)?, type_ref(entry), offset)
                                {
                                    fields.push(Field { name, ty, offset });
                                }
                            }
                            _ => {}
                        }
                    }
                    result.classes.insert(class, id);
                    result.types.insert(id, Type::Class { parent, fields });
                }
                _ => {}
            }
        }
        Ok(result)
    }

    pub fn function(&self, address: u64) -> Option<&FunctionVariables> {
        self.functions.get(&address)
    }

    pub fn ty(&self, id: TypeId) -> Option<&Type> {
        self.types.get(&id)
    }

    /// The producer emits inherited fields at their original offsets. Visit
    /// the ancestors before the subclass to preserve field declaration order.
    pub fn fields(&self, class: &str) -> Option<Vec<&Field>> {
        let mut id = *self.classes.get(class)?;
        let mut hierarchy = Vec::new();
        while let Some(Type::Class { parent, fields }) = self.ty(id) {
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
