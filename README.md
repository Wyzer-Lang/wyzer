# REWRITE BRANCH
Wyzer will undergo with it's 3rd rewrite with a newer memory model

## The Wyzer Programming Language
Wyzer is a statically typed, compiled, resource-oriented programming language with integrated distributed safety via choreographic programming and a perceus memory model.


## SORM
Static Ownership Resolution Model (SORM) is a memory model that is used in Wyzer to provide memory safety and distributed deadlock safety. Now what is SORM? SORM is a region-based memory management model. Under this every value basically is allocated inside a specific memory region owned by a single parent object, which allows the entire region to be freed in a single step when the owner is destroyed. By using automated static placement rules alongside minimal annotations for shared sibling values, SORM should gurantee memory safety at compile time while eliminating runtime overhead of a garbage collector or reference counting.

## Goals of the research (SORM memory model)
- memory safety which is established at compile time
- distributed deadlock safety, protocol agreement and cross-service correctness
- ease of use, somewhat close to reference counting or a garbage collector
- low runtime cost
- safe metaprogramming

## TODOS
- [ x ] Get started
- [ x ] Basic lexer , Parser and AST, checker and error printing
- [] Expand the language


Community: Join our Discord server: https://discord.gg/RhpPhkTrVu

## Notable Examples
- **donut.wyz**: donut.c reprogrammed in wyzer https://github.com/rudywasfound/donut.wyz
