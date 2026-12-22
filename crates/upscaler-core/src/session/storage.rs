// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! What the app keeps on disk, and removing it deliberately. Nothing prunes itself.

use super::types::*;
use super::{Result, Session, SessionError};
use crate::storage::{StorageInventory, StorageTier, format_size};
use std::path::Path;

impl Session {
    fn inventory(&self) -> StorageInventory {
        StorageInventory::new(&self.settings())
    }

    /// Everything the app is keeping, grouped by how safe it is to remove.
    pub fn storage_list(&self) -> Vec<StorageEntry> {
        self.inventory()
            .scan()
            .into_iter()
            .map(|i| StorageEntry {
                can_delete: i.can_delete(),
                size: format_size(i.bytes),
                tier: i.tier,
                group: i.group,
                label: i.label,
                path: i.path,
                bytes: i.bytes,
                note: i.note,
            })
            .collect()
    }

    /// Removes one stored item, named by its path as [`Session::storage_list`] gave it.
    /// Backups a game still relies on are refused, and so are kept backups: those go
    /// through [`Session::storage_remove_confirmed`].
    pub fn storage_remove(&self, path: &Path) -> Result<()> {
        self.remove_stored(path, false)
    }

    /// [`Session::storage_remove`] for a kept backup too, once the user has been told that
    /// the game files in it are lost and agreed.
    pub fn storage_remove_confirmed(&self, path: &Path) -> Result<()> {
        self.remove_stored(path, true)
    }

    fn remove_stored(&self, path: &Path, confirmed: bool) -> Result<()> {
        let inventory = self.inventory();
        let item = inventory
            .scan()
            .into_iter()
            .find(|i| i.path == path)
            .ok_or_else(|| {
                SessionError::msg(format!(
                    "{} is not in the app's storage list.",
                    path.display()
                ))
            })?;
        if !item.can_delete() {
            return Err(SessionError::msg(format!(
                "{} holds the original files of a game that is still modified. Remove \
                 OptiScaler or undo the swap in that game first.",
                item.label
            )));
        }
        if item.tier == StorageTier::KeptBackup && !confirmed {
            return Err(SessionError::msg(format!(
                "{} is kept: it may hold a game's only original files. Delete it on its own \
                 in Settings > Storage.",
                item.label
            )));
        }
        if inventory.delete(&item) {
            Ok(())
        } else {
            Err(SessionError::msg(format!(
                "Could not remove {}.",
                item.label
            )))
        }
    }
}
