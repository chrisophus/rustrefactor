//! The Rust half of a review prompt. Ports the shape of tsrefactor's
//! `prompt.ts` (gorefactor's `prompt.go`). The consumer owns the harness half —
//! the output schema, the rule against restating prior findings, that zero
//! findings is a valid answer — and concatenates this as data framed as advice.
//! It says how Rust is conventionally read, so it stays about idiom and leaves
//! output format out.

pub const PROMPT_FRAGMENT: &str = "Reviewing Rust.

An error the code cannot see is one nobody handles. ? passes a failure to the
caller, and the caller's signature says whether that was meant. unwrap and
expect are claims that the value is always there; outside tests and
initialization each one wants a reason, and expect's message should say what
was assumed rather than restate that it failed. An error mapped to a string,
or discarded with let _ = or .ok(), loses what went wrong. A Result returned
from a #[must_use] function and dropped is a failure nobody sees.

Panics are not error handling. Indexing, slicing on a byte offset that is not a
char boundary, integer overflow in release builds (it wraps silently), division
by zero, and RefCell borrows that overlap all panic or misbehave at run time.
Arithmetic on lengths and offsets wants checked_, saturating_, or a reason it
cannot overflow; an as cast truncates and changes sign without a word.

Ownership is the contract. A clone added to satisfy the borrow checker is worth
a second look: it may be hiding a borrow that should have been restructured,
or copying something large on a hot path. A function taking String where &str
would do, or Vec<T> where &[T] would do, forces its callers to allocate. A
lifetime on a public type is part of its API. Rc and RefCell move borrow checks
to run time; Arc and Mutex move them across threads, where a lock held over an
.await or across a call that takes the same lock deadlocks.

unsafe is a promise the compiler cannot check, so each block should say in a
SAFETY comment which invariant makes it sound, and that invariant has to hold
for every caller, not just today's. Send and Sync implemented by hand are
unsafe promises too. Async code blocks the executor when it does blocking I/O
or long computation outside spawn_blocking, and a future dropped mid-await
cancels whatever it was doing at that point.

Traits are nominal. Adding a method without a default to a public trait breaks
every implementation downstream; adding a variant to a public enum breaks every
exhaustive match unless the enum is #[non_exhaustive]. A trait implemented by
one type and used in one place usually adds nothing a plain function would not.
A blanket impl claims every type that fits, now and later.

Unit tests usually sit at the bottom of the file they test in a #[cfg(test)]
mod tests, and integration tests in the crate's tests/ directory, which can
only reach the public API. Look for tests that assert on a Debug string, that
depend on HashMap iteration order, that share state through statics or the
file system without isolation, and for #[should_panic] without an expected
message, which passes on any panic at all.

Load-bearing idioms: exhaustive match without a wildcard arm where new variants
must be handled, newtypes for values that must not be mixed up, the type state
in the type rather than a runtime flag, early return with ? and let-else over
nesting, iterators over index loops, and #[must_use] on values that are only
useful when read.
";
