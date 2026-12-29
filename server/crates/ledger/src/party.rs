//! Parties: who money belongs to or is for.

use crate::ids::PartyId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PartyKind {
    Household,
    Person,
    Business,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Party {
    pub id: PartyId,
    pub name: String,
    pub kind: PartyKind,
}
