# Wyzer Syntax

This document describes the current grammar and lexical rules of Wyzer.

## Lexical Rules

### Comments
- Line comment: `// ...` (until end of line)
- Doc comment: `/// ...` (until end of line)
- Block comment: `/* ... */` (multi-line, non-nested)

### Keywords
Reserved keywords:
- `var`, `const`, `comptime`
- `struct`, `fn`, `return`, `as`

Contextual keywords:
- `use` (recognized at top level for import declarations)

### Literals & Identifiers
- `Ident`: `[a-zA-Z_][a-zA-Z0-9_]*`
- `Number`: `[0-9]+`
- `Str`: `"..."` (single-line)

### Symbols
`~` `&` `!` `{` `}` `(` `)` `[` `]` `<` `>` `;` `:` `,` `.` `=` `->`

---

## Grammar (EBNF)

### Program & Top-Level Items
```ebnf
Program   := Item* ;
Item      := UseDecl | VarDecl | StructDecl | FnDecl ;
```

### Imports
```ebnf
UseDecl   := "use" Ident ( "." Ident )* ( "as" Ident )? ";"
           | "use" Ident ( "." Ident )* "." "{" UseItem ( "," UseItem )* ","? "}" ";" ;
UseItem   := Ident ( "as" Ident )? ;
```

### Variables
```ebnf
VarDecl   := "comptime"? ( "var" | "const" ) Ident ( ":" Type )? "=" Expr ";" ;
```
- `var`: mutable runtime variable.
- `const`: immutable runtime variable.
- `comptime var`: mutable compile-time variable.
- `comptime const`: immutable compile-time variable.

### Structs & Functions
```ebnf
StructDecl := "struct" Ident "{" Field* "}" ;
Field      := Ident ":" Type ";" ;

FnDecl     := "fn" Ident "(" ParamList? ")" ( "->" Type )? Block ;
ParamList  := Param ( "," Param )* ","? ;
Param      := Ident ":" Type "!"? ;
```

### Types
```ebnf
Type      := ( "~" | "&" )? Ident ( "<" Type ( "," Type )* ">" )? ;
```

### Blocks & Statements
```ebnf
Block     := "{" Stmt* "}" ;
Stmt      := VarDecl
           | ReturnStmt
           | Block
           | ExprStmt ;

ReturnStmt := "return" Expr? ( ";" | &"}" ) ;
ExprStmt   := Expr ( ";" | &"}" ) ;
```
> Like Rust, the final expression (or `return`) in a block right before `}` may omit the trailing `;`.

### Expressions
```ebnf
Expr       := Assignment ;
Assignment := Unary ( "=" Assignment )? ;
Unary      := "&" Unary | Postfix ;
Postfix    := Primary ( "." Ident | "(" ArgList? ")" | "[" Expr "]" )* ;
ArgList    := Expr ( "," Expr )* ","? ;
Primary    := Ident | Number | Str | "(" Expr ")" ;
```
