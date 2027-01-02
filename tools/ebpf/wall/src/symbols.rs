//! Turns addresses into functions. A process may end at any time, and its
//! address space with it, so an address becomes a place in a file as soon
//! as it arrives. The names are looked up once, after the recording.

use crate::hash::Map;
use crate::timeline::StackId;
use blazesym::symbolize::source::{Elf, Kernel, Source};
use blazesym::symbolize::{CodeInfo, Input, Symbolized, Symbolizer};
use blazesym::{MaybeDefault, inspect};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::ops::ControlFlow;
use std::os::fd::AsRawFd as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Place {
    Kernel(u64),
    /// an offset in the file with this number.
    File(u32, u64),
    /// an address in no file that is known.
    Nowhere(u64),
}

struct Mapping {
    from: u64,
    to: u64,
    offset: u64,
    /// none where code was made in memory.
    file: Option<u32>,
}

/// The file that was mapped. What has its path can be another file: the
/// program was built again, or sees other file systems.
struct Mapped {
    path: String,
    inode: u64,
    /// is none if it was gone too soon, or if too many files are open.
    file: Option<File>,
}

impl Mapped {
    /// A path that leads to the file, if there is one.
    fn readable(&self) -> Option<String> {
        let held = self.file.as_ref().and_then(|file| file.metadata().ok());
        let same = fs::metadata(&self.path).is_ok_and(|found| match held {
            Some(held) => (found.dev(), found.ino()) == (held.dev(), held.ino()),
            None => found.ino() == self.inode,
        });
        // debug information of its own is looked for beside the path.
        if same {
            return Some(self.path.clone());
        }
        let held = self.file.as_ref()?;
        Some(format!("/proc/self/fd/{}", held.as_raw_fd()))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Frame {
    pub name: String,
    pub module: String,
    pub file: String,
    pub line: u32,
}

impl Frame {
    pub fn named(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            ..Self::default()
        }
    }
}

/// how many stacks of a process are remembered as they came.
const MAX_SEEN: usize = 50_000;

#[derive(Default)]
pub struct Symbols {
    files: Vec<Mapped>,
    /// by path and inode.
    file_numbers: HashMap<(String, u64), u32>,
    processes: Map<u32, Vec<Mapping>>,
    /// those that mapped something since it was read.
    changed: HashSet<u32>,
    /// whether every change is told.
    pub told: bool,
    /// how many more files may be held open.
    pub spare: usize,
    /// files that were not held, for want of that.
    pub not_held: usize,
    places: Vec<Place>,
    place_numbers: Map<Place, u32>,
    /// how many addresses were in no file.
    nowhere: u64,
    stacks: Vec<Vec<u32>>,
    stack_numbers: Map<Vec<u32>, StackId>,
    /// the stacks of each process as they came, for as long as what it
    /// has mapped stays the same. most events have one that was there.
    seen: Map<u32, Map<Box<[u64]>, StackId>>,
}

/// The threads of a process, as far as it is there.
pub fn threads(tgid: u32) -> impl Iterator<Item = u32> {
    let entries = fs::read_dir(format!("/proc/{tgid}/task"));
    let entries = entries.into_iter().flatten().flatten();
    entries.filter_map(|entry| entry.file_name().to_str()?.parse().ok())
}

/// The executable mappings in `/proc/PID/maps`. `file` gives a number to
/// the file with a path and an inode that is mapped in a range.
fn mappings(text: &str, mut file: impl FnMut(&str, u64, [u64; 2]) -> u32) -> Vec<Mapping> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.splitn(6, ' ');
            let (from, to) = words.next()?.split_once('-')?;
            if !words.next()?.contains('x') {
                return None;
            }
            let hex = |text| u64::from_str_radix(text, 16).ok();
            let offset = hex(words.next()?)?;
            let inode = words.nth(1)?.parse().ok()?;
            let path = words.next().unwrap_or("").trim();
            let path = path.strip_suffix(" (deleted)").unwrap_or(path);
            let (from, to) = (hex(from)?, hex(to)?);
            Some(Mapping {
                from,
                to,
                offset,
                file: (!path.is_empty()).then(|| file(path, inode, [from, to])),
            })
        })
        .collect()
}

impl Symbols {
    /// The process replaced its address space.
    pub fn forget(&mut self, tgid: u32) {
        self.processes.remove(&tgid);
        self.seen.remove(&tgid);
    }

    /// The first thread of the process ended, and most often that is all.
    pub fn end(&mut self, tgid: u32) {
        self.seen.remove(&tgid);
    }

    /// The process mapped something.
    pub fn change(&mut self, tgid: u32) {
        self.changed.insert(tgid);
        self.seen.remove(&tgid);
    }

    /// Events were lost, and any process can have mapped something.
    pub fn doubt(&mut self) {
        self.changed.extend(self.processes.keys());
        self.seen.clear();
    }

    fn read_mappings(&mut self, tgid: u32) {
        let of = |id: u32| {
            let text = fs::read_to_string(format!("/proc/{id}/maps")).ok()?;
            (!text.is_empty()).then_some((id, text))
        };
        // a first thread that has ended has none, and others may go on.
        // gone already where none has. what is known of it stays.
        let Some((id, text)) = of(tgid).or_else(|| threads(tgid).find_map(of)) else {
            return;
        };
        let (files, numbers) = (&mut self.files, &mut self.file_numbers);
        let (spare, not_held) = (&mut self.spare, &mut self.not_held);
        let maps = mappings(&text, |path, inode, [from, to]| {
            *numbers.entry((path.to_owned(), inode)).or_insert_with(|| {
                let file = match *spare {
                    0 => {
                        *not_held += 1;
                        None
                    }
                    // the name has no zeros before the numbers.
                    _ => File::open(format!("/proc/{id}/map_files/{from:x}-{to:x}")).ok(),
                };
                *spare -= usize::from(file.is_some());
                files.push(Mapped {
                    path: path.to_owned(),
                    inode,
                    file,
                });
                files.len() as u32 - 1
            })
        });
        if !maps.is_empty() {
            self.processes.insert(tgid, maps);
            self.seen.remove(&tgid);
        }
    }

    fn user_place(&mut self, tgid: u32, address: u64, reread: &mut bool) -> Place {
        if self.changed.remove(&tgid) {
            self.read_mappings(tgid);
            *reread = true;
        }
        loop {
            let maps = self.processes.get(&tgid).map_or(&[][..], |maps| maps);
            if let Some(map) = maps
                .iter()
                .find(|map| (map.from..map.to).contains(&address))
            {
                return match map.file {
                    Some(file) => Place::File(file, address - map.from + map.offset),
                    None => Place::Nowhere(address),
                };
            }
            // one look for each stack, as an address can be in no file,
            // and none where a change would have been told.
            if *reread || (self.told && self.processes.contains_key(&tgid)) {
                return Place::Nowhere(address);
            }
            *reread = true;
            self.read_mappings(tgid);
        }
    }

    /// The number of a stack of which the first `kernel` are addresses in
    /// the kernel, and the others in the program.
    pub fn stack(&mut self, tgid: u32, stack: &[u64], kernel: usize) -> StackId {
        if let Some(&known) = self.seen.get(&tgid).and_then(|seen| seen.get(stack)) {
            return known;
        }
        let nowhere = self.nowhere;
        let id = self.new_stack(tgid, &stack[..kernel], &stack[kernel..]);
        // an address that is in no file can be in one the next time, where
        // a change is not told.
        if self.told || self.nowhere == nowhere {
            let seen = self.seen.entry(tgid).or_default();
            // one that recurses deeply can have a new one at each switch.
            if seen.len() >= MAX_SEEN {
                seen.clear();
            }
            seen.insert(stack.into(), id);
        }
        id
    }

    /// Both parts have the innermost frame first. The first address of each
    /// is an instruction that was about to run, and the others are where a
    /// call returns to.
    fn new_stack(&mut self, tgid: u32, kernel: &[u64], user: &[u64]) -> StackId {
        let mut reread = false;
        let mut stack = Vec::with_capacity(kernel.len() + user.len());
        let returns = |i: usize, address: u64| if i == 0 { address } else { address - 1 };
        for (i, &address) in kernel.iter().enumerate() {
            let place = Place::Kernel(returns(i, address));
            stack.push(self.number(place));
        }
        for (i, &address) in user
            .iter()
            .enumerate()
            .filter(|&(_, &address)| address != 0)
        {
            let place = self.user_place(tgid, returns(i, address), &mut reread);
            self.nowhere += u64::from(matches!(place, Place::Nowhere(_)));
            stack.push(self.number(place));
        }
        if let Some(&known) = self.stack_numbers.get(&stack) {
            return known;
        }
        self.stacks.push(stack.clone());
        let id = self.stacks.len() as StackId;
        self.stack_numbers.insert(stack, id);
        id
    }

    fn number(&mut self, place: Place) -> u32 {
        *self.place_numbers.entry(place).or_insert_with(|| {
            self.places.push(place);
            self.places.len() as u32 - 1
        })
    }

    /// Looks up every name. Gives the frames of each place, the outermost
    /// first: a place inside inlined calls has several.
    pub fn resolve(self) -> Resolved {
        let mut frames = vec![Vec::new(); self.places.len()];
        let mut by_file: HashMap<Option<u32>, Vec<(usize, u64)>> = HashMap::new();
        for (at, place) in self.places.iter().enumerate() {
            match *place {
                Place::Kernel(address) => by_file.entry(None).or_default().push((at, address)),
                Place::File(file, offset) => {
                    by_file.entry(Some(file)).or_default().push((at, offset));
                }
                Place::Nowhere(address) => {
                    frames[at] = vec![Frame {
                        name: format!("{address:#x}"),
                        ..Frame::default()
                    }];
                }
            }
        }
        let symbolizer = Symbolizer::builder().enable_demangling(false).build();
        for (file, wanted) in by_file {
            let addresses: Vec<u64> = wanted.iter().map(|&(_, address)| address).collect();
            let (source, input, module) = match file {
                None => {
                    let kernel = Kernel {
                        vmlinux: MaybeDefault::None,
                        debug_syms: false,
                        ..Kernel::default()
                    };
                    (
                        Source::Kernel(kernel),
                        Input::AbsAddr(&addresses[..]),
                        "[kernel]",
                    )
                }
                Some(file) => {
                    let mapped = &self.files[file as usize];
                    let name = mapped.path.rsplit('/').next().unwrap_or(&mapped.path);
                    (
                        // without the file, the addresses stay as they are.
                        Source::Elf(Elf::new(mapped.readable().unwrap_or_default())),
                        Input::FileOffset(&addresses[..]),
                        name,
                    )
                }
            };
            let found = symbolizer.symbolize(&source, input).unwrap_or_default();
            for (i, &(at, address)) in wanted.iter().enumerate() {
                frames[at] = match found.get(i) {
                    Some(Symbolized::Sym(sym)) => {
                        let outer = frame(&sym.name, module, sym.code_info.as_deref());
                        let inlined = sym
                            .inlined
                            .iter()
                            .map(|call| frame(&call.name, module, call.code_info.as_ref()));
                        std::iter::once(outer).chain(inlined).collect()
                    }
                    _ => vec![Frame {
                        name: format!("{address:#x}"),
                        module: module.to_owned(),
                        ..Frame::default()
                    }],
                };
            }
        }
        Resolved {
            stacks: self.stacks,
            frames,
        }
    }
}

fn frame(name: &str, module: &str, code: Option<&CodeInfo<'_>>) -> Frame {
    Frame {
        name: name.to_owned(),
        module: module.to_owned(),
        file: code.map_or_else(String::new, |code| {
            code.to_path().to_string_lossy().into_owned()
        }),
        line: code.and_then(|code| code.line).unwrap_or(0),
    }
}

pub struct Resolved {
    stacks: Vec<Vec<u32>>,
    frames: Vec<Vec<Frame>>,
}

/// the scheduler's own frames. a thread is in some of them whenever it is
/// not on a CPU. why it is there is what called them.
const SCHEDULER: [&str; 14] = [
    "__schedule",
    "schedule",
    "schedule_preempt_disabled",
    "schedule_timeout",
    "schedule_hrtimeout_range",
    "schedule_hrtimeout_range_clock",
    "io_schedule",
    "io_schedule_timeout",
    "schedule_idle",
    "preempt_schedule",
    "preempt_schedule_common",
    "preempt_schedule_thunk",
    "preempt_schedule_irq",
    "__cond_resched",
];

/// what every system call goes through before its own function, outermost
/// first, on arm64 and on x86-64.
const ENTRY: [&str; 9] = [
    "el0t_64_sync",
    "el0t_64_sync_handler",
    "el0_svc",
    "do_el0_svc",
    "el0_svc_common",
    "invoke_syscall",
    "entry_SYSCALL_64_after_hwframe",
    "do_syscall_64",
    "x64_sys_call",
];

impl Resolved {
    /// Whether a thread in this stack waits at a futex, which is for
    /// another thread, and which no device ends.
    pub fn at_futex(&self, id: StackId) -> bool {
        let places = match id {
            0 => &[][..],
            id => &self.stacks[id as usize - 1],
        };
        places.iter().any(|&place| {
            let frame = &self.frames[place as usize][0];
            frame.module == "[kernel]" && frame.name.contains("futex_wait")
        })
    }

    /// The frames of a stack, the outermost first, without the scheduler
    /// and the probe in it at the inner end, and without the entry to the
    /// kernel.
    pub fn stack(&self, id: StackId) -> impl Iterator<Item = &Frame> {
        let places: &[u32] = match id {
            0 => &[],
            id => &self.stacks[id as usize - 1],
        };
        let name = |place: &u32| &*self.frames[*place as usize][0].name;
        let kernel = |place: &u32| self.frames[*place as usize][0].module == "[kernel]";
        let switch = places
            .iter()
            .take_while(|place| kernel(place))
            .position(|place| name(place) == "__schedule");
        let inner = switch.map_or(0, |switch| {
            switch
                + places[switch..]
                    .iter()
                    .take_while(|place| kernel(place) && SCHEDULER.contains(&name(place)))
                    .count()
        });
        let places = &places[inner..];
        let (inside, outside) =
            places.split_at(places.iter().take_while(|place| kernel(place)).count());
        // the compiler names a part of a function `function.part.0`.
        let entry = |place: &&u32| ENTRY.contains(&name(place).split('.').next().unwrap_or(""));
        let entries = inside.iter().rev().take_while(entry).count();
        // the innermost stays: a stack that ends there has to say so.
        let inside = &inside[..(inside.len() - entries).max(inside.len().min(1))];
        outside
            .iter()
            .rev()
            .chain(inside.iter().rev())
            .flat_map(|&place| &self.frames[place as usize])
    }
}

/// Where the function that `wanted` names begins in the file `path`.
pub fn function(path: &Path, wanted: &str) -> Result<usize, String> {
    let mut source = inspect::source::Elf::new(path);
    source.debug_syms = false;
    let mut found: Vec<(String, usize)> = Vec::new();
    inspect::Inspector::new()
        .for_each(&inspect::source::Source::Elf(source), |symbol| {
            let name = format!("{:#}", rustc_demangle::demangle(&symbol.name));
            let same = *symbol.name == *wanted
                || name == wanted
                || name
                    .strip_suffix(wanted)
                    .is_some_and(|before| before.ends_with("::"));
            if let (true, blazesym::SymType::Function, Some(offset)) =
                (same, symbol.sym_type, symbol.file_offset)
            {
                found.push((name, offset as usize));
            }
            ControlFlow::Continue(())
        })
        .map_err(|error| format!("{}: {error}", path.display()))?;
    // one function can have several names.
    found.sort_by_key(|&(_, offset)| offset);
    found.dedup_by_key(|&mut (_, offset)| offset);
    match &found[..] {
        [] => Err(format!(
            "{} has no function {wanted}. It can be inlined, or its symbols stripped.",
            path.display()
        )),
        [(_, offset)] => Ok(*offset),
        several => {
            let names: Vec<&str> = several.iter().take(8).map(|(name, _)| &**name).collect();
            Err(format!(
                "{} functions are named {wanted} in {}: {}",
                several.len(),
                path.display(),
                names.join(", ")
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stack_that_was_seen_is_looked_up_again_after_the_mappings_are_read() {
        // the test is a process whose mappings can be read.
        let tgid = std::process::id();
        let mut symbols = Symbols::default();
        symbols.read_mappings(tgid);
        let here = symbols.processes[&tgid][0].from + 16;
        let first = symbols.stack(tgid, &[here], 0);
        // another file was there when it was seen.
        symbols.processes.get_mut(&tgid).unwrap()[0].offset += 0x1000;
        assert_eq!(symbols.stack(tgid, &[here], 0), first);
        symbols.read_mappings(tgid);
        symbols.processes.get_mut(&tgid).unwrap()[0].offset += 0x1000;
        assert_ne!(symbols.stack(tgid, &[here], 0), first);
    }

    #[test]
    fn stacks_that_are_all_different_are_not_remembered_for_ever() {
        let mut symbols = Symbols::default();
        for address in 0..3 * MAX_SEEN as u64 {
            symbols.stack(1, &[address << 12 | 0xffff_8000_0000_0000], 1);
        }
        assert!(symbols.seen[&1].len() <= MAX_SEEN);
        assert_eq!(symbols.stacks.len(), 3 * MAX_SEEN);
    }

    #[test]
    fn a_stack_that_was_seen_is_looked_up_again_after_a_change() {
        // no process has this id, so what is set here stays.
        const NONE: u32 = u32::MAX;
        for change in [
            Symbols::forget,
            Symbols::change,
            |symbols: &mut Symbols, _| {
                symbols.doubt();
            },
        ] {
            let mut symbols = Symbols {
                told: true,
                ..Symbols::default()
            };
            let ask = |symbols: &mut Symbols, file| {
                let mapping = Mapping {
                    from: 0x1000,
                    to: 0x2000,
                    offset: 0,
                    file: Some(file),
                };
                symbols.processes.insert(NONE, vec![mapping]);
                symbols.stack(NONE, &[0x1100, 0x1200], 0)
            };
            let first = ask(&mut symbols, 1);
            // it was not told of this one.
            assert_eq!(ask(&mut symbols, 2), first);
            change(&mut symbols, NONE);
            let second = ask(&mut symbols, 2);
            assert_ne!(second, first);
            change(&mut symbols, NONE);
            assert_eq!(ask(&mut symbols, 1), first);
        }
    }

    /// the names that are left of a stack, the outermost first. a `*` is
    /// before those of the kernel.
    fn shown(stack: &[&str]) -> String {
        let frame = |name: &&str| match name.strip_prefix('*') {
            Some(name) => Frame {
                module: "[kernel]".to_owned(),
                ..Frame::named(name)
            },
            None => Frame::named(name),
        };
        let resolved = Resolved {
            stacks: vec![(0..stack.len() as u32).collect()],
            frames: stack.iter().map(|name| vec![frame(name)]).collect(),
        };
        let names: Vec<&str> = resolved.stack(1).map(|frame| &*frame.name).collect();
        names.join(" ")
    }

    #[test]
    fn the_scheduler_and_the_entry_are_left_out() {
        let entry = ["*invoke_syscall.constprop.0", "*el0_svc", "*el0t_64_sync"];
        let wait = [
            "*probe",
            "*__schedule",
            "*schedule",
            "*futex_wait",
            "*do_futex",
        ];
        let stack = [&wait[..], &entry, &["lock", "main"]].concat();
        assert_eq!(shown(&stack), "main lock do_futex futex_wait");
        // a sample in the kernel has no `__schedule`.
        let stack = [&["*clear_page", "*do_fault"][..], &entry, &["main"]].concat();
        assert_eq!(shown(&stack), "main do_fault clear_page");
        // preempted on the way out.
        let stack = [&["*__schedule", "*schedule"][..], &entry, &["main"]].concat();
        assert_eq!(shown(&stack), "main invoke_syscall.constprop.0");
        // x86-64 calls the scheduler through a thunk of its own.
        let stack = [
            "*__schedule",
            "*preempt_schedule_common",
            "*preempt_schedule",
            "*preempt_schedule_thunk",
            "*futex_wake",
            "*__x64_sys_futex",
            "*x64_sys_call",
            "*do_syscall_64",
            "*entry_SYSCALL_64_after_hwframe",
            "main",
        ];
        assert_eq!(shown(&stack), "main __x64_sys_futex futex_wake");
        // functions of the program can have any name.
        assert_eq!(
            shown(&["schedule", "el0_svc", "main"]),
            "main el0_svc schedule"
        );
        assert_eq!(shown(&["*__schedule", "*schedule"]), "");
    }

    #[test]
    fn executable_mappings_are_read() {
        let maps = "\
aaaa0000-aaaa2000 r-xp 00001000 fe:01 42                 /usr/bin/with space (deleted)
aaaa2000-aaaa3000 rw-p 00003000 fe:01 42                 /usr/bin/with space
ffff0000-ffff1000 r-xp 00000000 00:00 0                  [vdso]
ffff2000-ffff3000 r-xp 00000000 00:00 0
";
        let mut files = Vec::new();
        let found = mappings(maps, |path, inode, [from, to]| {
            files.push(format!("{from:x}-{to:x} {inode} {path}"));
            files.len() as u32 - 1
        });
        assert_eq!(
            files,
            [
                "aaaa0000-aaaa2000 42 /usr/bin/with space",
                "ffff0000-ffff1000 0 [vdso]"
            ]
        );
        let found: Vec<_> = found
            .iter()
            .map(|m| (m.from, m.to, m.offset, m.file))
            .collect();
        assert_eq!(
            found,
            [
                (0xaaaa_0000, 0xaaaa_2000, 0x1000, Some(0)),
                (0xffff_0000, 0xffff_1000, 0, Some(1)),
                // code that was made in memory.
                (0xffff_2000, 0xffff_3000, 0, None),
            ]
        );
    }
}
