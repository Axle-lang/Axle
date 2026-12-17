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
//! 1. The seam (`os_env`) is reached from the primed readers and nowhere else.
//! 2. `os_thread::spawn` still primes each of them. A reader that stopped
//!    being primed is the same defect with the call site left in place.
//!
//! And the table is held to the code it names: a row whose file is gone, or no
//! longer reads the environment, is reported. A row is a licence to read, and
//! one that matches nothing is room for an unprimed read to return under its
//! path.
//!
//! Whether a reader *caches* is a property of flow, so it is held by shape
//! instead, in [`super::env_cache_shape`]: the seam offers no bare read, and
//! its cache types are built in a `static` and nowhere else.
//!
//! # One table, both halves
//!
//! Each row is a reader **and** the prime that makes it sound. Split across two
//! lists, a row could be added to one and forgotten in the other — a file
//! granted the right to read without the duty that makes reading safe, and a
//! gate reporting OK over exactly the bug it exists to close. So the table is
//! pairs, and the list of readers is a projection of it.

use super::{item_is_test_gated, line_of, Pass};
use crate::corpus::{Corpus, SourceFile};
use crate::report::{Finding, Report, Rule};

pub struct EnvReadIsPrimed;

/// The crate this rule is about.
pub(super) const RUNTIME: &str = "axle_runtime";

/// The seam's own module: it *describes* the read, it does not make one.
pub(super) const SEAM: &str = "ffi/os_env.rs";

/// The seam module's own name — the path segment a caller reaches it through,
/// and the name a `use` may rename.
const SEAM_MODULE: &str = "os_env";

/// Where the priming happens.
const SPAWN: &str = "concurrency/thread/os_thread.rs";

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
    // The carrier pool's size, read when the first `spawn` boots the pool —
    // a thread creation, primed at the same door as the three above.
    Primed {
        file: "host/cpu_count.rs",
        prime_in: "cpu_count",
        prime: "prime",
    },
    // The cap on the CPU level the SIMD probe records. The probe runs first in
    // `main`, before any thread, but the cache is primed here all the same:
    // the order of `main`'s prologue is not this file's to promise.
    Primed {
        file: "simd_dispatch/level_cap.rs",
        prime_in: "level_cap",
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
        self.every_row_still_reads(corpus, report);
    }
}

/// The repository-relative path with `/` separators on every platform.
pub(super) fn slash_path(file: &SourceFile) -> String {
    file.path.to_string_lossy().replace('\\', "/")
}

impl EnvReadIsPrimed {
    /// Rule 1 — nobody but a primed reader calls into the seam.
    fn no_third_caller(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.production() {
            if file.crate_name() != Some(RUNTIME) {
                continue;
            }

            let path = slash_path(file);
            if path.contains(SEAM) || TABLE.iter().any(|r| path.contains(r.file)) {
                continue;
            }

            for (line, found) in seam_calls(&file.ast) {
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
        let found = corpus
            .production()
            .find(|f| f.crate_name() == Some(RUNTIME) && slash_path(f).contains(SPAWN));
        let Some(spawn) = found else {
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

    /// Rule 3 — every row still names a runtime file that reads the
    /// environment. A row whose file moved or stopped reading licenses
    /// nothing real, and the next unprimed read written at its path passes
    /// rule 1 unseen.
    fn every_row_still_reads(&self, corpus: &Corpus, report: &mut Report) {
        for row in TABLE {
            let reads = corpus.production().any(|f| {
                f.crate_name() == Some(RUNTIME)
                    && slash_path(f).contains(row.file)
                    && !seam_calls(&f.ast).is_empty()
            });

            if reads {
                continue;
            }
            report.push(Finding {
                rule: Rule::EnvReadIsNotPrimed,
                file: row.file.into(),
                line: 0,
                found: format!(
                    "`{}` is a row of the primed table, and no runtime file there reads \
                     the environment",
                    row.file
                ),
                remedy: "point the row at the file that reads now, or delete the row and \
                         its prime: the table only names real readers, and a stale row is \
                         a licence for an unprimed read to come back under its path"
                    .to_string(),
            });
        }
    }
}

/// Calls into the environment seam, however the module was brought into scope.
struct SeamCalls {
    /// Every name a path may reach the seam through: the module's own name, and
    /// whatever an aliasing `use` renamed it to (`use …::os_env as env;`).
    seam_names: Vec<String>,
    out: Vec<(usize, String)>,
}

/// Every call into the environment seam in one file, however the module was
/// brought into scope.
///
/// Two visits, so an alias is known before any path is matched whatever the
/// item order: first the names the seam answers to, then the paths reaching
/// it. Returning the findings, not a collector, means no caller can forget to
/// drive the second visit and read an empty file as clean.
fn seam_calls(file: &syn::File) -> Vec<(usize, String)> {
    let mut aliases = AliasedSeam { out: Vec::new() };
    syn::visit::Visit::visit_file(&mut aliases, file);
    let mut seam_names = vec![SEAM_MODULE.to_string()];
    seam_names.extend(aliases.out);
    let mut calls = SeamCalls {
        seam_names,
        out: Vec::new(),
    };
    syn::visit::Visit::visit_file(&mut calls, file);
    calls.out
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

            if names.out.iter().any(|n| n == SEAM_MODULE) {
                self.out
                    .push((line_of(u.use_token.span), format!("use …{SEAM_MODULE}")));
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

    /// Any path that goes *through* the seam — a segment naming it with
    /// something after it — is a use of the seam, whatever it names there.
    fn visit_path(&mut self, path: &'ast syn::Path) {
        let segs: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        let through_the_seam = segs
            .iter()
            .rev()
            .skip(1)
            .any(|seg| self.seam_names.contains(seg));
        if through_the_seam {
            let line = path.segments.last().map_or(0, |s| line_of(s.ident.span()));
            self.out.push((line, segs.join("::")));
        }
        syn::visit::visit_path(self, path);
    }
}

/// Every `a::b()` call, as `(Some(a), b)`.
struct CalledNames {
    out: Vec<(Option<String>, String)>,
}

impl<'ast> syn::visit::Visit<'ast> for CalledNames {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        if item_is_test_gated(item) {
            return;
        }
        syn::visit::visit_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        if super::impl_item_is_test_gated(item) {
            return;
        }
        syn::visit::visit_impl_item(self, item);
    }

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

/// The name an import of the seam was renamed to, in production code.
///
/// A rename inside a test-gated item names nothing a production call can reach,
/// and collecting it would make an unrelated `env` in production read as the
/// seam.
struct AliasedSeam {
    out: Vec<String>,
}

impl<'ast> syn::visit::Visit<'ast> for AliasedSeam {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        if item_is_test_gated(item) {
            return;
        }
        syn::visit::visit_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        if super::impl_item_is_test_gated(item) {
            return;
        }
        syn::visit::visit_impl_item(self, item);
    }

    fn visit_use_rename(&mut self, node: &'ast syn::UseRename) {
        if node.ident == SEAM_MODULE {
            self.out.push(node.rename.to_string());
        }
        syn::visit::visit_use_rename(self, node);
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

    /// A rename is its own tree variant, reached by neither visitor above. Only
    /// the left of the `as` is reported: the right is a fresh local name, and
    /// flagging it would redden an unrelated module renamed `env`.
    fn visit_use_rename(&mut self, node: &'ast syn::UseRename) {
        self.out.push(node.ident.to_string());
        syn::visit::visit_use_rename(self, node);
    }
}
