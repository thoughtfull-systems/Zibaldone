use std::collections::BTreeMap;

use super::State;
use zib_core::address::{Address, MachineKey};
use zib_core::pairing::Party;
use zib_core::store::Store;
use zib_core::{Error, Id, Result, Space};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Share {
    Available,
    Removed,
    Shared,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct SyncMachine {
    pub id: Id,
    pub key: MachineKey,
    pub name: String,
    pub spaces: Vec<(Id, String, Share)>,
}

impl State {
    /// Lists paired machines and members of local spaces, including machines that joined by invite.
    pub(crate) async fn sync_machines(&self) -> Vec<SyncMachine> {
        let store = self.store.lock().await;
        let paired: BTreeMap<_, _> = store.paired().into_iter().map(|p| (p.machine, p)).collect();
        let mut machines: BTreeMap<_, _> = paired
            .values()
            .filter(|p| p.machine != store.config.id)
            .map(|p| {
                (
                    p.machine,
                    SyncMachine {
                        id: p.machine,
                        key: p.key,
                        name: p.name.clone(),
                        spaces: Vec::new(),
                    },
                )
            })
            .collect();
        let mut memberships = BTreeMap::new();
        let mut spaces: Vec<_> = store.config.spaces.iter().collect();
        spaces.sort_by_key(|(_, space)| space.name.to_lowercase());
        for &(&id, _) in &spaces {
            let Ok(space) = self.space(id).await else {
                continue;
            };
            let space = space.lock().await;
            for member in space.machines().into_iter().filter(|m| m.id != space.machine()) {
                let share = if member.removed.is_some() { Share::Removed } else { Share::Shared };
                memberships.insert((member.id, id), share);
                if share == Share::Shared {
                    machines.entry(member.id).or_insert_with(|| SyncMachine {
                        id: member.id,
                        key: member.key,
                        name: member.name,
                        spaces: Vec::new(),
                    });
                }
            }
        }
        let mut machines: Vec<_> = machines.into_values().collect();
        for machine in &mut machines {
            let available = paired.contains_key(&machine.id).then_some(Share::Available);
            for &(&id, space) in &spaces {
                if let Some(share) = memberships.get(&(machine.id, id)).copied().or(available) {
                    machine.spaces.push((id, space.name.clone(), share));
                }
            }
        }
        machines.sort_by_key(|m| m.name.to_lowercase());
        machines
    }

    /// The machines that can share `space` through the Share space dialog.
    pub(crate) async fn sharing(&self, space_id: Id) -> Result<Vec<(Party, bool)>> {
        let store = self.store.lock().await;
        let space = self.space(space_id).await?;
        let machines: BTreeMap<_, _> =
            space.lock().await.machines().into_iter().map(|m| (m.id, m)).collect();
        Ok(store
            .paired()
            .into_iter()
            .filter(|p| p.machine != store.config.id)
            .filter_map(|p| match machines.get(&p.machine) {
                Some(m) if m.removed.is_some() => None,
                member => Some((p, member.is_some())),
            })
            .collect())
    }

    /// Shares a space with a paired machine. Returns false if the offer awaits a later sync.
    pub(crate) async fn share_space(&self, space_id: Id, machine: Id) -> Result<bool> {
        let (party, name) = {
            let store = self.store.lock().await;
            let party = store.paired().into_iter().find(|p| p.machine == machine);
            let party =
                party.ok_or_else(|| Error::NotFound(format!("paired machine {machine}")))?;
            let space = self.space(space_id).await?;
            let mut space = space.lock().await;
            if machine == space.machine() {
                return Err(Error::Space("this machine already holds the space".into()));
            }
            space.add_machine(party.machine, party.key, &party.name, party.policy)?;
            self.save_membership(&store, space_id, &space)?;
            let name = store.config.spaces.get(&space_id).map(|e| e.name.clone());
            (party, name)
        };
        let address = Address { key: party.key, hints: Vec::new() };
        Ok(self.node.offer(space_id, name, &address).await.is_ok())
    }

    /// Stops sharing one space, or removes a machine from every local space and forgets it.
    pub(crate) async fn remove_sync_machine(&self, machine: Id, space: Option<Id>) -> Result<()> {
        let mut store = self.store.lock().await;
        if machine == store.config.id {
            return Err(Error::Space("can't remove this machine".into()));
        }
        let spaces: Vec<_> = match space {
            Some(id) => vec![id],
            None => store.config.spaces.keys().copied().collect(),
        };
        for id in spaces {
            let space = self.space(id).await?;
            let mut space = space.lock().await;
            if space.machines().iter().any(|m| m.id == machine) {
                space.remove_machine(machine)?;
                self.save_membership(&store, id, &space)?;
            }
        }
        if space.is_none() {
            store.remove_paired(machine)?;
        }
        Ok(())
    }

    fn save_membership(&self, store: &Store, id: Id, space: &Space) -> Result<()> {
        if let Err(error) = store.save_space(space) {
            self.changed_here(id);
            return Err(error);
        }
        self.soon.notify_one();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::POLICY;
    use zib_core::channel::Dirs;

    #[tokio::test]
    async fn removes_space_membership_and_forgets_pairing() {
        let root = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(root.path());
        let state = State::for_test(dirs.clone()).await.unwrap();
        let first = state.spaces().await[0].0;
        let second = state.create_space("Second").await.unwrap();
        let paired = Party {
            key: MachineKey([21; 32]),
            machine: Id::generate(),
            name: "Laptop".into(),
            policy: POLICY,
        };
        let invited = Id::generate();
        state.store.lock().await.add_paired(&paired).unwrap();
        for id in [first, second] {
            let space = state.space(id).await.unwrap();
            space
                .lock()
                .await
                .add_machine(paired.machine, paired.key, &paired.name, paired.policy)
                .unwrap();
        }
        state
            .space(first)
            .await
            .unwrap()
            .lock()
            .await
            .add_machine(invited, MachineKey([22; 32]), "Desktop", POLICY)
            .unwrap();
        let machines = state.sync_machines().await;
        assert_eq!(machines.iter().map(|m| m.id).collect::<Vec<_>>(), [invited, paired.machine]);
        assert_eq!(
            machines[1].spaces.iter().map(|(_, _, share)| *share).collect::<Vec<_>>(),
            [Share::Shared, Share::Shared]
        );

        state.remove_sync_machine(paired.machine, Some(first)).await.unwrap();
        assert_eq!(state.sync_machines().await[1].spaces[0].2, Share::Removed);
        assert!(state.share_space(first, paired.machine).await.is_err());
        assert_eq!(state.sharing(first).await.unwrap(), []);
        state.remove_sync_machine(paired.machine, None).await.unwrap();
        assert_eq!(state.sync_machines().await[0].id, invited);
        state.node.close().await;

        let store = Store::open(&dirs, POLICY).unwrap();
        assert_eq!(store.paired(), []);
        for id in [first, second] {
            let space = store.load_space(id).unwrap();
            assert!(space.machines().iter().any(|m| m.id == paired.machine && m.removed.is_some()));
        }
        assert!(store.load_space(first).unwrap().members().iter().any(|m| m.id == invited));
    }
}
