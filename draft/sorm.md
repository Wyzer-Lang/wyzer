# SORM (Static Ownership Resolution Model)

Wyzer utilises a Static Ownership Resolution Model to identify where data is stored and then automatically release it (rather than using a dedicated garbage collector and/or calling free).

---

## How SORM works

Typically memory is either managed by hand (potentially leading to use after free and memory leaks) or is tracked by a garbage collector or reference counter (incuring extra memory costs and causing arbitrary halts during execution), Wyzer provides an alternative compile time region based memory control using SORM where each function and structure (owner) defines its own region and all values are stored within the region of whichever function/structure they are defined in. 

Upon exiting a function, and when a structure is deleted, Wyzer releases all memory held in that region in one go so basically, there is no object-level free() function and no reference counting or no garbage collection process to analyse memory at runtime.

As mentioned above one of the more complex aspects of region based memory systems is allowing multiple locations to refer to the same data. For example, both a Logger and Validator may access a common Config structure. To indicate that multiple locations should share data, we add a `~` modifier to the relevant field(s). At compile time, Wyzer identifies the most senior common owner of both of these locations and automatically adds the shared data to this owner’s region. Since `~T` provides a reference to (rather than a copy of) data held within a region, re-locating a structure does not cause re-location of any shared data it refers to.

For groups of data (such as in `Vec`), Wyzer allows data to be organised contiguously for efficient processing (good for both iterating and cache performance). However, this can cause data to be moved. To avoid this when constructing data structures such as trees and graphs (where nodes directly reference each other), Wyzer provides `Stable`. Memory for `Stable` is allocated in blocks and once allocated, data is never moved.

Prior to executing your program, the Wyzer compiler statically analyses your code to ensure that references do not extend beyond the lifetime of their associated region, shared (`~`) data is not modified using shared references and that two different data-writing locations do not reference the same data (aliasing). It also ensures that destructors do not attempt to access data from neighbours which have already been released (particularly where cycles exist). Thus, Wyzer provides memory safe, ‘managed’ style memory handling without incurring any runtime costs for memory management.


Below are the rules of SORM.
---

## Rules

### 1. Data ownership and sharing

- **`T`**: Owned. You own some data. Once your struct or function has finished, Wyzer will automatically release this data.

- **`&T`**: Borrow. A pointer to someone else’s data (which they own). Note that you do NOT own any data, you simply can view data owned by others.

- **`~T`**:  Shared. Also known as a ‘shared reference’. Points to data which is shared between two or more parties none of which own this data. Wyzer will automatically place this data into the nearest parent (or current function) which does own all of the shared data.

- **`T!`**: Function mutable parameter. Enables functions to modify data

### 2. Where to store data, and when to use `&` and `~`

- Use `&T` if one party owns data (owned by another party). For instance a child may store a reference to a Parent (as &Parent), and also a local variable can store a reference to another local variable (as `&other_local`). Both within the same function. Again, Wyzer understands which party will release data first.

- Use `~T` where two (or more) distinct parties both access the same data (neither of which owns the other). For instance both `Logger` and `Validator` may access the same `Config` data. Neither owns the other. Trying to use `&Config` in this situation will result in an error (`needs-tilde`). Instead use `~Config`. Wyzer will add the `Config` data into a common owning party (such as `App` or `main`) so that both `Logger` and `Validator` can access it.

- Multiple `~` fields in a struct. A struct can contain multiple `~` fields which point to the same data (for instance `Cursor { buffer: ~Buffer; pos: ~Buffer; }`). Wyzer adds the `Buffer` data into the `Cursor`.

- No recursive structs. Structs cannot contain a direct reference to themselves (for instance `struct Node { next: Node; }`), as this would necessitate an infinitely large amount of memory (`infinite-size`). Instead put such structs into either a `Vec` or `Stable` to store them.

### 3. Ensuring references remain valid (and so avoiding ‘dangling’ pointers)

- Never return references to local variables. As noted above, local variables are released once their enclosing function has finished. So returning a reference to a local variable (either `&local` or `&local.field`) is not permitted (`dangling-ref`).

- Avoid having references out-live the data they refer to. For instance if variable `r` is defined in an external block and variable `y` is defined within an internal `{ ... }` block then assigning `r = &y` is disallowed (`dangling-ref`) as `y` is freed when the `}` is encountered, whilst `r` remains in use.

- Functions returning references: If a function (for example `pick_first`) always returns just the first of it’s arguments (such as `&x` and `&y`), then Wyzer knows that the return value only relies upon x (rather than y). Consequently `s = pick_first(&x, &y)` can be allowed to out live y.

### 4. Altering data, and restrictions on aliasing

- You cannot alter data via `~T`: It is not possible to change data using `~T`. Data accessed using `~` (shared) references cannot be changed. Trying to do so causes an error (shared-write).
- You cannot reassign `const` variables: Variables declared as `const` (or `comptime const`) cannot be reassigned (`immutable-assign`).
- You cannot have more than one writer at a time (`alias-conflict`):
  - You cannot supply the same variable both as a mutable (`!`) and `&` reference in the same function call, for example `append(v, &v)` is disallowed.
  - Nor can you supply the same variable as two `!` (mutable) arguments in the same function call so for example `swap(x, x)` is disallowed. However `swap(v[0], v[1])` is permitted as it is clear that `0` and `1` refer to different positions. Both `swap(v[0], v[0])` and `swap(v[i], v[j])` are disallowed.

### 5. `Vec` and `Stable`

Wyzer provides two types of list depending on whether items can be moved around in memory:

- **`Vec`**: Fast and contiguous. Items are stored consecutively in a single area of memory. When items are inserted (`push`), removed or modified Wyzer may move them to different areas of memory. As a result any `&` or `~` references to items within a `Vec` will become invalid (`stale-ref`) following a `push` or `remove` operation.
   - **Note**: A `Vec<~Node>` (list of pointers) however can be expanded, as moving items within a `Vec` does NOT cause the `Node`s they refer to to be moved.
- **`Stable`**: Items never move in memory. This means that references to items within a `Stable` continue to remain valid even as items are added (`push`ed) to the list. Use `Stable` for structures such as trees and graphs (and similar) where nodes refer to other nodes. Note that even with `Stable`, removing items causes any references to them to become invalid (`stale-ref`).
  - Freed spaces are only re-used if no part of a program ever accesses (`&` or `~`) `T`. Otherwise freed spaces remain until their owning entity is freed.

### 6. Do not move data whilst it is referenced

- If any entity retains a live reference (via `&`) to some data (for example `root` has children with `parent: Option<&Node>` which refer back to `root`) then you cannot move that data (for example by returning it or adding it to a collection) (`move-while-borrowed`).
- Either construct data in its final location or insert it into a `Stable`.

### 7. Cycles and destruction (`drop`)

- Cycles are permitted for instance two local variables can refer to each other (using for example `Option<~Node>`).
- Keep destructors simple like a destructor method (`fn drop(...)`) is prohibited from accessing data using `~` fields (`shared-drop-read`). When destroying nodes in cycles one node will always be destroyed before the other. Whilst destroying a node it may access data which has already been disposed of (for instance `self.next`).

### 8. Known limitations and future work

- Allocating in another’s memory space (test 13B): Automatically place newly created nodes (within function `push_back(tail: Node!, v: Int)`, for example) into `tail`’s memory space so that they live there.
- Multi-threading (test 22, test 23): Guidelines for sharing and changing data between threads.