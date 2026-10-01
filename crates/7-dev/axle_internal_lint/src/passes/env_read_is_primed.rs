//! Every environment read is cached before the first thread exists.
//!
//! Reading the environment is not thread-safe against a concurrent `setenv`,
//! and the runtime cannot stop a program from calling one. What it can do is
//! read each variable once, from the main thread, before any other thread can
//! exist — so the readers cache, and `os_thread::spawn` primes every cache
//! before it creates a thread.
//!
//! Two halves, and the second is what makes the first mean anything:
//!
//! 1. `os_env::is_set` / `os_env::read_ascii` are called from the primed
//!    readers and nowhere else.
//! 2. `os_thread::spawn` still primes each of them. A reader that stopped
//!    being primed is the same defect with the call site left in place.
//!
//! # One table, both halves
//!
//! Each row is a reader **and** the prime that makes it sound. Split across two
//! lists, a row could be added to one and forgotten in the other — a file
//! granted the right to read without the duty that makes reading safe, and a
//! gate reporting OK over exactly the bug it exists to close. So the table is
//! pairs, and the list of readers is a projection of it.

use super::{item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

pub struct EnvReadIsPrimed;

/// The crate this rule is about.
const RUNTIME: &str = "axle_runtime";

/// The seam's own module: it *describes* the read, it does not make one.
const SEAM: &str = "ffi/os_env.rs";

/// Where the priming happens.
const SPAWN: &str = "concurrency/thread/os_thread.rs";

/// The two reading functions.
const READERS: &[&str] = &["is_set", "read_ascii"];

/// A file allowed to read the environment, and the prime that answers for it.
struct Primed {
    /// Path fragment of the caching reader.
    file: &'static str,
    /// The module the prime is called through, **as written at the call**.
    ///
    /// Not derived from the file name: a module is reached by the path its
    /// parent re-exports it under, so `profile/dump.rs` is primed by
    /// `profile::prime` and a derivation would look for `dump::prime` and find
    /// nothing. Two fields rather than one string, so there is no spelling here
    /// to parse and nothing to be malformed.
    prime_in: &'static str,
    /// The function that fills the cache.
    prime: &'static str,
}

/// The table. A row is a file that was *made* safe, not a file excused.
const TABLE: &[Primed] = &[
    // The backtrace-verbosity flag.
    Primed {
        file: "exception/verbose.rs",
        prime_in: "verbose",
        prime: "prime",
    },
    // The last-level-cache size override.
    Primed {
        file: "host/llc.rs",
        prime_in: "llc",
        prime: "prime",
    },
    // The profile's destination. Read here rather than at write time because
    // the write happens from the `atexit` hook and from the interrupt writer
    // thread, which is exactly when the read would be unsound.
    Primed {
        file: "profile/dump.rs",
        prime_in: "profile",
        prime: "prime",
    },
];

impl Pass for EnvReadIsPrimed {
    fn rule(&self) -> Rule {
        Rule::EnvReadIsNotPrimed
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        self.no_third_caller(corpus, report);
        self.spawn_still_primes(corpus, report);
    }
}

impl EnvReadIsPrimed {
    /// Rule 1 — nobody but a primed reader calls into the seam.
    fn no_third_caller(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.production() {
            if file.crate_name() != Some(RUNTIME) {
                continue;
            }
            let path = file.path.to_string_lossy().replace('\\', "/");
            if path.contains(SEAM) || TABLE.iter().any(|r| path.contains(r.file)) {
                continue;
            }
            let mut w = SeamCalls { out: Vec::new() };
            syn::visit::Visit::visit_file(&mut w, &file.ast);
            for (line, found) in w.out {
                report.push(Finding {
                    rule: Rule::EnvReadIsNotPrimed,
                    file: file.path.clone(),
                    line,
                    found,
                    remedy: "cache it in one of the primed readers, and prime that cache \
                             from `os_thread::spawn`. An unprimed read queries the \
                             environment from whichever thread reaches it first"
                        .to_string(),
                });
            }
        }
    }

    /// Rule 2 — `spawn` still fills every cache the table grants.
    fn spawn_still_primes(&self, corpus: &Corpus, report: &mut Report) {
        let Some(spawn) = corpus.production().find(|f| {
            f.crate_name() == Some(RUNTIME)
                && f.path.to_string_lossy().replace('\\', "/").contains(SPAWN)
        }) else {
            report.push(Finding {
                rule: Rule::EnvReadIsNotPrimed,
                file: SPAWN.into(),
                line: 0,
                found: "the spawning module was not read".to_string(),
                remedy: "this rule's second half is that `os_thread::spawn` primes every \
                         cached reader; without that file it checks only half of itself"
                    .to_string(),
            });
            return;
        };

        let mut called = CalledNames { out: Vec::new() };
        syn::visit::Visit::visit_file(&mut called, &spawn.ast);
        for row in TABLE {
            let primed = called
                .out
                .iter()
                .any(|(owner, name)| name == row.prime && owner.as_deref() == Some(row.prime_in));
            if primed {
                continue;
            }
            report.push(Finding {
                rule: Rule::EnvReadIsNotPrimed,
                file: spawn.path.clone(),
                line: 0,
                found: format!("{}::{}() is not called here", row.prime_in, row.prime),
                remedy: format!(
                    "`{}` caches an environment read, and a cache nobody fills is read \
                     from whichever thread reaches it first — the race this rule closes. \
                     Prime it before the thread is created, or stop reading there",
                    row.file
                ),
            });
        }
    }
}

/// Calls into the environment seam, however the module was brought into scope.
struct SeamCalls {
    out: Vec<(usize, String)>,
}

impl<'ast> syn::visit::Visit<'ast> for SeamCalls {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        if item_is_test_gated(item) {
            return;
        }
        // A `use` of the seam is the other spelling of reaching it: the call
        // below it is then bare, and a rule reading only qualified calls sees
        // neither.
        if let syn::Item::Use(u) = item {
            let mut names = UsedNames { out: Vec::new() };
            syn::visit::visit_item_use(&mut names, u);
            if names.out.iter().any(|n| n == "os_env") {
                self.out
                    .push((line_of(u.use_token.span), "use …os_env".to_string()));
            }
        }
        syn::visit::visit_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        if super::impl_item_is_test_gated(item) {
            return;
        }
        syn::visit::visit_impl_item(self, item);
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        let segs: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        if let [.., owner, name] = segs.as_slice() {
            if owner == "os_env" && READERS.contains(&name.as_str()) {
                let line = path.segments.last().map_or(0, |s| line_of(s.ident.span()));
                self.out.push((line, format!("os_env::{name}")));
            }
        }
        syn::visit::visit_path(self, path);
    }
}

/// Every `a::b()` call, as `(Some(a), b)`.
struct CalledNames {
    out: Vec<(Option<String>, String)>,
}

impl<'ast> syn::visit::Visit<'ast> for CalledNames {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*call.func {
            let segs: Vec<String> = p
                .path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .collect();
            match segs.as_slice() {
                [.., owner, name] => self.out.push((Some(owner.clone()), name.clone())),
                [name] => self.out.push((None, name.clone())),
                [] => {}
            }
        }
        syn::visit::visit_expr_call(self, call);
    }
}

/// The last segment of every path a `use` tree names.
struct UsedNames {
    out: Vec<String>,
}

impl<'ast> syn::visit::Visit<'ast> for UsedNames {
    fn visit_use_path(&mut self, node: &'ast syn::UsePath) {
        self.out.push(node.ident.to_string());
        syn::visit::visit_use_path(self, node);
    }

    fn visit_use_name(&mut self, node: &'ast syn::UseName) {
        self.out.push(node.ident.to_string());
    }
}
