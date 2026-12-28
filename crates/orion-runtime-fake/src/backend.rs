use super::Fault;
use orion_domain::*;
use orion_errors::{Code, Result};
use orion_runtime_api::*;
use std::collections::HashMap;

#[derive(Debug)]
struct Instance {
    fence: Fence,
    generation: Generation,
    phase: Phase,
    counter: u64,
}
impl Instance {
    fn validate(&self, c: Context) -> Result<()> {
        if self.fence != c.fence || self.generation != c.generation {
            return Err(Code::StaleFence);
        }
        if self.phase == Phase::Deleted {
            return Err(Code::NotFound);
        }
        Ok(())
    }
}
#[derive(Default)]
pub struct Fake {
    instances: HashMap<(Scope, SandboxId), Instance>,
    fault: Option<Fault>,
}
impl Fake {
    pub fn inject(&mut self, f: Fault) {
        self.fault = Some(f)
    }
    pub fn live_count(&self) -> usize {
        self.instances
            .values()
            .filter(|s| s.phase != Phase::Deleted)
            .count()
    }
    fn check(&mut self, c: Context) -> Result<()> {
        c.check(0)?;
        match self.fault.take() {
            None => Ok(()),
            Some(Fault::Delay(ms)) => c.check(ms),
            Some(Fault::Crash) => Err(Code::Unavailable),
            Some(Fault::Malformed) => Err(Code::Internal),
            Some(Fault::StaleFence) => Err(Code::StaleFence),
            Some(Fault::Capacity) => Err(Code::ResourceExhausted),
            Some(Fault::LostActivation) => Err(Code::OutcomeUnknown),
        }
    }
    fn ready(&mut self, c: Context) -> Result<&mut Instance> {
        self.check(c)?;
        let i = self
            .instances
            .get_mut(&(c.scope, c.sandbox))
            .ok_or(Code::NotFound)?;
        i.validate(c)?;
        if i.phase != Phase::Ready {
            return Err(Code::Conflict);
        }
        Ok(i)
    }
    fn change(&mut self, c: Context, from: Phase, to: Phase) -> Result<()> {
        self.check(c)?;
        let i = self
            .instances
            .get_mut(&(c.scope, c.sandbox))
            .ok_or(Code::NotFound)?;
        if i.fence != c.fence || c.generation < i.generation {
            return Err(Code::StaleFence);
        }
        if i.phase == to && c.generation == i.generation {
            return Ok(());
        }
        if i.phase != from || c.generation != i.generation.next()? {
            return Err(Code::Conflict);
        }
        i.generation = c.generation;
        i.phase = to;
        Ok(())
    }
}
impl Backend for Fake {
    fn registration(&self) -> Registration {
        Registration {
            template: "dev.v1",
            kind: BackendKind::Development,
            capabilities: [
                Capability::Script,
                Capability::TemplateClone,
                Capability::TemplateRewind,
            ]
            .into(),
        }
    }
    fn create(&mut self, c: Context) -> Result<()> {
        let lost = matches!(self.fault, Some(Fault::LostActivation));
        if lost {
            c.check(0)?;
            self.fault = None;
        } else {
            self.check(c)?;
        }
        let key = (c.scope, c.sandbox);
        if let Some(i) = self.instances.get(&key) {
            return i.validate(c);
        }
        if self.instances.len() >= 1024 {
            return Err(Code::ResourceExhausted);
        }
        self.instances.insert(
            key,
            Instance {
                generation: c.generation,
                fence: c.fence,
                phase: Phase::Ready,
                counter: 0,
            },
        );
        if lost {
            return Err(Code::OutcomeUnknown);
        }
        Ok(())
    }
    fn inspect(&self, c: Context) -> Result<Phase> {
        c.check(0)?;
        let i = self
            .instances
            .get(&(c.scope, c.sandbox))
            .ok_or(Code::NotFound)?;
        i.validate(c)?;
        Ok(i.phase)
    }
    fn exec(&mut self, c: Context, execution: Execution<'_>, max_bytes: usize) -> Result<Output> {
        let i = self.ready(c)?;
        let (value, exit_code, increment) = match execution {
            Execution::Component("increment") => (
                i.counter
                    .checked_add(1)
                    .ok_or(Code::ResourceExhausted)?
                    .to_string(),
                0,
                true,
            ),
            Execution::Component("read") => (i.counter.to_string(), 0, false),
            Execution::Component("fixture") => ("first\nsecond\n".to_owned(), 0, false),
            Execution::Component("fail") => (String::new(), 1, false),
            _ => return Err(Code::UnsupportedCapability),
        };
        if max_bytes > 65536 || value.len() > max_bytes {
            return Err(Code::ResourceExhausted);
        }
        if increment {
            i.counter += 1
        }
        Ok(Output {
            stderr: Vec::new(),
            stdout: value.into_bytes(),
            exit_code,
        })
    }
    fn rewind(&mut self, c: Context) -> Result<()> {
        self.ready(c)?.counter = 0;
        Ok(())
    }
    fn clone_template(&mut self, src: Context, dst: Context) -> Result<()> {
        if src.scope != dst.scope {
            return Err(Code::Forbidden);
        }
        self.ready(src)?;
        if self.instances.contains_key(&(dst.scope, dst.sandbox)) {
            return Err(Code::Conflict);
        }
        self.create(dst)
    }
    fn hibernate(&mut self, c: Context) -> Result<()> {
        self.change(c, Phase::Ready, Phase::Hibernated)
    }
    fn restore(&mut self, c: Context) -> Result<()> {
        self.change(c, Phase::Hibernated, Phase::Ready)
    }
    fn terminate(&mut self, c: Context) -> Result<()> {
        self.check(c)?;
        let key = (c.scope, c.sandbox);
        if !self.instances.contains_key(&key) && self.instances.len() >= 1024 {
            return Err(Code::ResourceExhausted);
        }
        let i = self.instances.entry(key).or_insert(Instance {
            generation: c.generation,
            fence: c.fence,
            phase: Phase::Deleted,
            counter: 0,
        });
        if c.fence != i.fence || c.generation < i.generation {
            return Err(Code::StaleFence);
        }
        i.generation = c.generation;
        i.phase = Phase::Deleted;
        i.counter = 0;
        Ok(())
    }
}
