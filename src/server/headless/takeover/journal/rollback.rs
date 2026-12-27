//! Standbys have not been permitted to read or write. A partially promoted
//! group belongs to the source, with only proven exits removed. Record that
//! exact repair before replacing either the cold or the private checkpoint.
use super::*;

#[derive(Serialize, Deserialize)]
struct Repair {
    rollback: bool,
    request: Reservation,
    before: [[u8; 32]; 2],
    source: HandoffManifest,
    promoted: Vec<u32>,
}

impl Decision {
    pub fn committed(&self) -> io::Result<bool> {
        let mut advanced = HashSet::new();
        let mut ended = HashSet::new();
        // The host keeps its socket briefly after reporting an exit. Avoid
        // handing startup an unidentified socket after pruning its ticket.
        let deadline = Instant::now() + Duration::from_secs(7);
        let group = matches!(self.connection, Connections::Group { .. });
        for (id, ticket, connection) in self.members() {
            let status = match ticket.inspect() {
                Ok(status) => status,
                Err(error)
                    if group
                        && crate::cli::server_not_running_error(&error)
                        && !platform::process_exists(ticket.pid) =>
                {
                    ended.insert(id);
                    continue;
                }
                Err(error) => return Err(error),
            };
            let promoted = status.generation != ticket.generation;
            if promoted
                && (status.generation != self.next_ticket(id)?.generation
                    || status.owner.is_some_and(|owner| owner != connection))
            {
                return Err(io::Error::other("takeover controller changed unexpectedly"));
            }
            if group && status.exit.is_some() {
                loop {
                    match ticket.inspect() {
                        Err(error) if crate::cli::server_not_running_error(&error) => break,
                        Ok(s) if s.exit.is_some() && Instant::now() < deadline => {
                            std::thread::sleep(Duration::from_millis(50));
                        }
                        _ => return Err(io::Error::other("exited supervisor still present")),
                    }
                }
                ended.insert(id);
            } else if promoted {
                if status.exit.is_some() {
                    return Err(io::Error::other("takeover controller exited"));
                }
                advanced.insert(id);
            }
        }
        if advanced.len() == self.members().count() {
            return Ok(true);
        }
        if self.progress.confirmed {
            return Err(io::Error::other("confirmed group takeover regressed"));
        }
        if !advanced.is_empty() || !ended.is_empty() {
            self.repair_source(&advanced, &ended)?;
        }
        Ok(false)
    }

    fn repair_source(
        &self,
        advanced: &HashSet<&TerminalId>,
        ended: &HashSet<&TerminalId>,
    ) -> io::Result<()> {
        let api = self.request.source_api()?;
        let bytes = runtime::read_checkpoint(&api)?.ok_or(io::ErrorKind::NotFound)?;
        let mut source: HandoffManifest = serde_json::from_slice(&bytes)?;
        reattach::validate_mapping(&source)?;
        let recovery = source.recovery.as_ref().ok_or(io::ErrorKind::InvalidData)?;
        let before = reboot::fingerprints(&self.request)?;
        if recovery.boot != self.request.boot
            || recovery.scope != Some(registration::scope(&api)?)
            || self.progress.before != Some(before)
        {
            return Err(io::Error::other("source changed during group rollback"));
        }
        let mut promoted = Vec::new();
        for (id, original, _) in self.members() {
            let raw = recovery
                .bindings
                .get(id)
                .ok_or(io::ErrorKind::InvalidData)?;
            let slot = raw
                .or_else(|| {
                    recovery
                        .detached
                        .iter()
                        .find_map(|(k, (tid, _))| (tid == id).then_some(*k))
                })
                .ok_or(io::ErrorKind::InvalidData)?;
            let saved = source
                .supervisors
                .get_mut(&slot)
                .ok_or(io::ErrorKind::InvalidData)?;
            if !saved.same_host(original)
                || saved.pid != original.pid
                || saved.cursor != original.cursor
                || saved.generation != original.generation
            {
                return Err(io::Error::other("rollback supervisor changed"));
            }
            if advanced.contains(id) {
                *saved = self.next_ticket(id)?.clone();
                promoted.push(slot);
            }
        }
        for id in ended {
            layout::extract_member(&mut source, id)?;
        }
        let repair = Repair {
            rollback: true,
            request: self.request.clone(),
            before,
            source,
            promoted,
        };
        repair.validate()?;
        write(&self.progress.name, &repair)?;
        repair.apply()
    }
}

impl Repair {
    fn validate(&self) -> io::Result<()> {
        let api = self.request.source_api()?;
        let recovery = self
            .source
            .recovery
            .as_ref()
            .ok_or(io::ErrorKind::InvalidData)?;
        if api == self.request.target_api()?
            || recovery.boot != self.request.boot
            || recovery.scope != Some(registration::scope(&api)?)
            || serde_json::to_vec(&self.source)?.len() > LIMIT
        {
            return Err(io::Error::other("invalid group rollback checkpoint"));
        }
        if !self.source.supervisors.is_empty() {
            reattach::validate_mapping(&self.source)?;
        }
        Ok(())
    }

    fn apply(&self) -> io::Result<()> {
        let api = self.request.source_api()?;
        let cold = self.request.boot != batch::boot_id()?;
        if cold {
            reboot::previous(&api, &self.request.boot)?;
            reboot::previous(&self.request.target_api()?, &self.request.boot)?;
        }
        let [source, target] = reboot::fingerprints(&self.request)?;
        if target != self.before[1]
            || (source != self.before[0]
                && !reboot::matches_layout(
                    &serde_json::from_slice(&reboot::load(&self.request.source)?)?,
                    &self.source.snapshot,
                )?)
        {
            return Err(io::Error::other("group rollback layouts changed"));
        }
        if cold {
            return save_layout(&self.request.source, &self.source.snapshot);
        }
        for slot in &self.promoted {
            self.source
                .supervisors
                .get(slot)
                .ok_or(io::ErrorKind::InvalidData)?
                .publish_owner(&api)?;
        }
        persist(&self.request.source, &self.source)
    }
}

pub(super) fn resume(name: &str) -> io::Result<()> {
    let repair: Repair = read(name)?;
    let _exchange = Exchange::new(repair.request.transaction.clone())?;
    if name != JOURNAL && name != format!("{JOURNAL}-{}", repair.request.transaction) {
        return Err(io::Error::other("rollback transaction mismatch"));
    }
    repair.validate()?;
    repair.apply()?;
    remove(name)
}
