//! Save only to a current Library grant. Reuse the reviewed-edit writer so a
//! changed folder, an excluded name or a collision never overwrites user data.
use super::project_commit::{FileChange, FileContent};
use super::{DesktopService, ProjectGrant, open_grant_root};
use cloak_core::{PrivateInboxStore, safe_library_slug};
use uuid::Uuid;

impl DesktopService {
    pub fn save_inbox_to_library(
        &self,
        generation: u64,
        item_id: Uuid,
        grant: &ProjectGrant,
    ) -> Result<String, String> {
        let check = || {
            let g = self.lock_inner();
            if g.meta.locked
                || g.meta.service_generation != generation
                || g.workspace_agent.current_grant(&grant.id, grant.generation) != Some(grant)
            {
                return Err("Folder access changed. Select the folder again.".to_owned());
            }
            Ok(())
        };
        check()?;
        let mut inbox = PrivateInboxStore::open(&self.data_dir());
        let item = inbox.get(item_id).ok_or("Reopen this Inbox item.")?;
        let root = open_grant_root(grant)?;
        let slug = safe_library_slug(&item.title);
        let stem = slug.strip_suffix(".md").unwrap_or(&slug);
        let text = format!("# {}\n\n{}\n", item.title, item.content);
        for i in 1..=1000 {
            let path = if i == 1 {
                slug.clone()
            } else {
                format!("{stem}-{i}.md")
            };
            if let Some(file) = root.read(&path)? {
                // Retrying after the file landed but its Inbox update failed is safe.
                if file.text != text {
                    continue;
                }
            } else {
                check()?;
                root.apply_one(&FileChange {
                    path: path.clone(),
                    destination: None,
                    before: None,
                    after: Some(FileContent { text: text.clone(), mode: 0o600 }),
                    selected: true,
                }).map_err(|_| "Couldn’t save this note. Check the folder’s write access or choose another folder.")?;
            }
            check()?;
            let location = format!("{}/{path}", grant.name);
            inbox
                .record_promotion(item_id, &format!("Library: {location}"))
                .map_err(|_| format!("Saved {location}. Retry to update Inbox."))?;
            return Ok(location);
        }
        Err("Choose a different folder for this note.".to_owned())
    }
}
