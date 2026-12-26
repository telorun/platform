//! Memory is admitted, never promised twice: every instance has all it may take, and there is room beside
//! them for the largest one again, so that any one rollout can start before it stops. No Node twin.

use std::collections::BTreeMap;

/// What an environment's instances take.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Claim {
    /// What the environment has beside its instances while any runs.
    pub overhead_mib: u64,
    pub memory_mib: u64,
    pub cpu_millicores: u64,
    pub instances: u32,
    /// Its instances are replaced one by one, with one more while they are.
    pub surges: bool,
    /// What the agent itself runs beside each instance: held against what there is, never against what applications
    /// may take, and in nothing that is told of what they have.
    pub beside_memory_mib: u64,
    pub beside_cpu_millicores: u64,
}

impl Claim {
    fn memory(&self) -> u64 {
        let overhead = if self.instances > 0 { self.overhead_mib } else { 0 };
        self.memory_mib.saturating_mul(u64::from(self.instances)).saturating_add(overhead)
    }

    /// The same with what runs beside each instance counted as its own.
    fn whole(&self) -> Self {
        Self {
            memory_mib: self.memory_mib.saturating_add(self.beside_memory_mib),
            cpu_millicores: self.cpu_millicores.saturating_add(self.beside_cpu_millicores),
            ..*self
        }
    }

    fn surge(&self) -> u64 {
        if self.surges && self.instances > 0 {
            self.memory_mib
        } else {
            0
        }
    }
}

/// What there is to give.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Room {
    /// What applications may take.
    pub memory_mib: u64,
    pub cpu_millicores: u64,
    /// What there is for them and what runs beside them.
    pub whole_memory_mib: u64,
    pub whole_cpu_millicores: u64,
}

impl Room {
    /// Where nothing runs beside an instance.
    pub fn of(memory_mib: u64, cpu_millicores: u64) -> Self {
        Self { memory_mib, cpu_millicores, whole_memory_mib: memory_mib, whole_cpu_millicores: cpu_millicores }
    }
}

#[derive(Debug, Default)]
pub struct Admission {
    claims: BTreeMap<String, Claim>,
    /// Instances beyond a claim, while a rollout has one.
    surges: BTreeMap<String, u64>,
}

impl Admission {
    pub fn claim(&mut self, of: &str, claim: Claim) {
        self.claims.insert(of.to_owned(), claim);
    }

    pub fn release(&mut self, of: &str) {
        self.claims.remove(of);
        self.surges.remove(of);
    }

    /// How many of the instances asked for there is room for, with what every other environment has.
    pub fn fitting(&self, of: &str, wanted: Claim, room: Room) -> u32 {
        if wanted.cpu_millicores > room.cpu_millicores || wanted.whole().cpu_millicores > room.whole_cpu_millicores {
            return 0;
        }
        let fits = |instances: &u32| {
            let wanted = Claim { instances: *instances, ..wanted };
            let others = self.claims.iter().filter(|(id, _)| *id != of).map(|(_, claim)| *claim);
            let all = || others.clone().chain([wanted]);
            let taken = |claim: fn(&Claim) -> Claim| {
                let memory = all().fold(0u64, |sum, of| sum.saturating_add(claim(&of).memory()));
                memory.saturating_add(all().map(|of| claim(&of).surge()).max().unwrap_or(0))
            };
            taken(|claim| *claim) <= room.memory_mib && taken(Claim::whole) <= room.whole_memory_mib
        };
        (1..=wanted.instances).rev().find(fits).unwrap_or(0)
    }

    /// Whether an environment may have one instance beyond its claim now. It has it until it gives it back.
    pub fn surge(&mut self, of: &str, memory_mib: u64, room: Room) -> bool {
        let claimed = self.claims.values().fold(0u64, |sum, claim| sum.saturating_add(claim.memory()));
        let others = self.surges.iter().filter(|(id, _)| *id != of).map(|(_, memory)| memory);
        let surging = others.fold(0u64, |sum, memory| sum.saturating_add(*memory));
        let fits = claimed.saturating_add(surging).saturating_add(memory_mib) <= room.memory_mib;
        // What was admitted before there was less room is not held up by itself.
        if fits || surging == 0 {
            self.surges.insert(of.to_owned(), memory_mib);
            return true;
        }
        false
    }

    pub fn settle(&mut self, of: &str) {
        self.surges.remove(of);
    }

    /// Memory, CPU and instances given.
    pub fn allocated(&self) -> (u64, u64, u64) {
        self.claims.values().fold((0, 0, 0), |(memory, cpu, instances), claim| {
            let of = u64::from(claim.instances);
            (memory + claim.memory(), cpu.saturating_add(claim.cpu_millicores.saturating_mul(of)), instances + of)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_is_always_room_for_the_largest_rollout() {
        let room = Room::of(2048, 2000);
        let claim = |memory_mib, instances, surges| Claim { memory_mib, cpu_millicores: 1000, instances, surges, ..Claim::default() };
        let mut admission = Admission::default();
        assert_eq!(admission.fitting("a", claim(512, 4, true), room), 3);
        admission.claim("a", claim(512, 2, true));
        assert_eq!(admission.fitting("b", claim(512, 2, true), room), 1);
        // One that stops before it starts needs no more than itself, and leaves the others theirs.
        assert_eq!(admission.fitting("b", claim(512, 2, false), room), 1);
        assert_eq!(admission.fitting("b", claim(600, 1, false), room), 0);
        // Its own present claim is not counted against what replaces it.
        assert_eq!(admission.fitting("a", claim(512, 3, true), room), 3);
        assert_eq!(admission.fitting("a", Claim { cpu_millicores: 4000, ..claim(1, 1, true) }, room), 0);
        admission.claim("b", claim(512, 1, true));
        assert!(admission.surge("a", 512, room) && !admission.surge("b", 512, room));
        admission.settle("a");
        assert!(admission.surge("b", 512, room));
        assert_eq!(admission.allocated(), (1536, 3000, 3));
    }

    #[test]
    fn what_runs_beside_an_instance_is_held_against_what_there_is_and_never_against_what_applications_may_take() {
        let counted = Claim {
            memory_mib: 512,
            cpu_millicores: 1000,
            instances: 1,
            surges: true,
            beside_memory_mib: 32,
            beside_cpu_millicores: 50,
            ..Claim::default()
        };
        // Capped at what the application and its replacement take, it is replaced as often as is asked.
        let capped = Room { memory_mib: 1024, cpu_millicores: 1000, whole_memory_mib: 4096, whole_cpu_millicores: 4000 };
        let mut admission = Admission::default();
        for _ in 0..2 {
            assert_eq!(admission.fitting("a", counted, capped), 1);
            admission.claim("a", counted);
        }
        assert_eq!(admission.allocated(), (512, 1000, 1));
        // The machine itself has to have room for both, of either.
        let machine = |whole_memory_mib, whole_cpu_millicores| Room { whole_memory_mib, whole_cpu_millicores, ..capped };
        assert_eq!(admission.fitting("a", counted, machine(1088, 1050)), 1);
        assert_eq!(admission.fitting("a", counted, machine(1087, 1050)), 0);
        assert_eq!(admission.fitting("a", counted, machine(1088, 1049)), 0);
    }
}
