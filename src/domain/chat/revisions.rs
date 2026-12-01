use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Clone, Default)]
pub(crate) struct Revisions {
    pub version: u64,
    pub messages: BTreeMap<usize, u64>,
    pub traces: BTreeMap<usize, TraceRevision>,
}

#[derive(Clone, Default)]
pub(crate) struct TraceRevision {
    pub version: u64,
    pub steps: BTreeMap<usize, u64>,
}

impl Revisions {
    pub(crate) fn touch(&mut self) -> u64 {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        self.version = NEXT.fetch_add(1, Ordering::Relaxed) + 1;
        self.version
    }

    pub(crate) fn message(&mut self, position: usize) {
        let version = self.touch();
        self.messages.insert(position, version);
    }

    pub(crate) fn trace(&mut self, position: usize, steps: usize) {
        let version = self.touch();
        self.traces.insert(
            position,
            TraceRevision {
                version,
                steps: (0..steps).map(|step| (step, version)).collect(),
            },
        );
    }

    pub(crate) fn step(&mut self, trace: usize, position: usize) {
        let version = self.touch();
        let trace = self.traces.entry(trace).or_default();
        trace.version = version;
        trace.steps.insert(position, version);
    }

    pub(crate) fn truncate(&mut self, messages: usize, traces: usize) {
        self.messages.retain(|position, _| *position < messages);
        self.traces.retain(|position, _| *position < traces);
    }
}
