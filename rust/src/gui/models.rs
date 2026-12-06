//! Keeping Slint list models in step with freshly built rows. Each list on screen is one
//! long-lived `VecModel`; after every event the page code builds its rows from scratch and
//! `sync` changes only the rows that differ. Unchanged rows keep their widgets, so focus,
//! scroll position and half-typed text survive a refresh.

use std::rc::Rc;

use slint::{Model, ModelRc, VecModel};

/// A list model shared between `App` (which updates it) and the window (which shows it).
pub type List<T> = Rc<VecModel<T>>;

pub fn list<T: Clone + 'static>() -> List<T> {
    Rc::new(VecModel::default())
}

/// The handle a Slint property takes for `list`.
pub fn handle<T: Clone + 'static>(list: &List<T>) -> ModelRc<T> {
    ModelRc::from(list.clone())
}

/// Make `list` hold exactly `rows`, touching only rows that changed.
pub fn sync<T: Clone + PartialEq + 'static>(list: &List<T>, rows: Vec<T>) {
    let new_len = rows.len();
    for (i, row) in rows.into_iter().enumerate() {
        if i < list.row_count() {
            if list.row_data(i).as_ref() != Some(&row) {
                list.set_row_data(i, row);
            }
        } else {
            list.push(row);
        }
    }
    while list.row_count() > new_len {
        list.remove(list.row_count() - 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_grows_shrinks_and_updates_in_place() {
        let model: List<i32> = list();
        sync(&model, vec![1, 2, 3]);
        assert_eq!(model.iter().collect::<Vec<_>>(), vec![1, 2, 3]);
        sync(&model, vec![1, 5]);
        assert_eq!(model.iter().collect::<Vec<_>>(), vec![1, 5]);
        sync(&model, Vec::new());
        assert_eq!(model.row_count(), 0);
    }
}
