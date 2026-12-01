//! a difference of a resource with what brings it about. The plan shows the same list that the apply
//! does, so nothing is compared a second time, in another way

use crate::api::{DiffItem, Error, Resource, Result};

/// a difference, and what `C` changes it in place; none when only a recreate does
#[derive(Debug)]
pub struct Change<C> {
    item: DiffItem,
    how: Option<C>,
}

impl<C> Change<C> {
    pub fn in_place(item: DiffItem, how: C) -> Self {
        Change {
            item,
            how: Some(how),
        }
    }

    pub fn recreate(
        name: impl Into<String>,
        expected: impl ToString,
        actual: impl ToString,
    ) -> Self {
        Change {
            item: DiffItem::recreate(name, expected, actual),
            how: None,
        }
    }

    pub fn with_actual(mut self, actual: Option<impl ToString>) -> Self {
        self.item = self.item.with_actual(actual);
        self
    }
}

/// what the plan shows
pub(crate) fn items<C>(changes: Vec<Change<C>>) -> Vec<DiffItem> {
    changes.into_iter().map(|change| change.item).collect()
}

/// what an apply does to the resource that is there. One that only a recreate changes refuses all of
/// it, before anything is written: a registry destroys the resource first
pub(crate) fn of_existing<C>(resource: &impl Resource, changes: Vec<Change<C>>) -> Result<Vec<C>> {
    let recreates: Vec<String> = changes
        .iter()
        .filter(|change| change.how.is_none())
        .map(|change| change.item.log_text())
        .collect();
    if !recreates.is_empty() {
        return Err(Error::RecreateRefused {
            resource: resource.log_text(),
            changes: recreates.join(", "),
        });
    }
    Ok(of_created(changes))
}

/// what an apply does to the resource it just created: what the create could not set. The api can
/// answer before the rest is there, e.g. the volumes of a server
pub(crate) fn of_created<C>(changes: Vec<Change<C>>) -> Vec<C> {
    changes
        .into_iter()
        .filter_map(|change| change.how)
        .collect()
}
