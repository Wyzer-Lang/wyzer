# Wyzer Error Reference

Every diagnostic emitted by Wyzer has a stable `ERRXXXX` code so `bud help ERRXXXX` can display documentation for it.

---

## Lexer & Syntax (`ERR0001` - `ERR0009`)

### `ERR0001` (`lexer`): Lexical error
The lexer encountered an invalid character or an unterminated string, char, or block comment.

### `ERR0002` (`syntax`): Syntax error
The parser encountered unexpected tokens that do not match Wyzer's grammar.

---

## Types & Structs (`ERR0101` - `ERR0109`)

### `ERR0101` (`unknown-type`): Unknown type
A struct field, variable, or function signature refers to a type that is neither built-in nor declared.

### `ERR0102` (`duplicate-struct`): Duplicate struct declaration
Two structs in the same program share the same name.

### `ERR0103` (`infinite-size`): Infinite-size struct
A struct contains itself directly by value. Use a collection like `Vec<T>` or `Stable<T>`, or a reference (`&T` / `~T`).

---

## SORM Ownership & Safety (`ERR0201` - `ERR0209`)

### `ERR0201` (`needs-tilde`): Shared reference requires `~`
A bare `&T` reference is only allowed when one owner contains the other. Use `~T` when unrelated structs or locals share data.

### `ERR0202` (`dangling-ref`): Dangling reference
A reference outlives the value it points to (for example, returning `&local` or assigning an inner-block reference to an outer variable).

### `ERR0203` (`stale-ref`): Stale reference
A reference was used after its target was mutated, relocated by `Vec` growth, or removed.

### `ERR0204` (`shared-write`): Write through shared (`~`) handle
Shared (`~T`) handles are read-only. Mutate the value through its owner or a unique `!` parameter instead.

### `ERR0205` (`alias-conflict`): Aliasing conflict in call
The same variable was passed both mutably and by `&`, or passed to multiple `!` (mutable) parameters in the same call.

### `ERR0206` (`immutable-assign`): Cannot assign to `const` variable
Variables declared with `const` or `comptime const` cannot be reassigned.

### `ERR0207` (`move-while-borrowed`): Cannot move value with live references
A value cannot be moved by `return`, `push`, or by-value call while live references point to it.

### `ERR0208` (`shared-drop-read`): Destructor reads through `~` field
A `drop` function cannot read through a `~` field, because in a cycle the target may already have been dropped.

### `ERR0209` (`no-source`): Reference return has no source parameter
A function that returns a reference (`&T`) must have a reference parameter to derive its lifetime from.

### `ERR0210` (`escapes-callee`): Local allocation escapes into caller parameter
A value allocated in the callee's frame cannot be stored as a reference into a caller-owned parameter; construct it in a caller-owned `Stable` pool instead.

### `ERR0211` (`summary-mismatch`): Function body contradicts declared summary clause
An exported function's body returns or invalidates a parameter not permitted by its declared `from` or `invalidates` clause.

---

## Concurrency (`ERR0301`)

### `ERR0301` (`data-race`): Concurrent data race
Two threads write to or unsafely alias the same data without synchronization.

---

## Runtime (`ERR0401`)

### `ERR0401` (`runtime`): Runtime error
An execution error occurred at run time (such as division by zero, out-of-bounds index, or unknown function call).
