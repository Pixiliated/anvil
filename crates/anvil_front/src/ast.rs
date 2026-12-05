//! Syntax tree straight from the parser. The checker turns it into the typed IR in `ir.rs`.

use crate::span::Span;

#[derive(Clone, Debug)]
pub struct Ident {
    pub name: String,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct File {
    pub items: Vec<Item>,
}

#[derive(Clone, Debug)]
pub enum Item {
    Import(ImportDecl),
    Unit(UnitDecl),
    Const(ConstDecl),
    Struct(StructDecl),
    Enum(EnumDecl),
    Fn(Box<FnDecl>),
    Interface(InterfaceDecl),
    Test(TestDecl),
    Layout(LayoutDecl),
}

/// `layout Desc { addr: 64 at 0, len: 32 at 8 }`: fields of raw memory at byte offsets from an
/// address, 8, 16, 32 or 64 bits wide. `bits Pte { present: 1 at 0, frame: 40 at 12 }`: fields of
/// one i64, any width at a bit offset. Each declares accessors called on its name (SPEC, "Layouts").
#[derive(Clone, Debug)]
pub struct LayoutDecl {
    pub public: bool,
    /// `bits`, not `layout`.
    pub bits: bool,
    pub name: Ident,
    pub fields: Vec<LayoutField>,
    pub span: Span,
}

/// `len: 32 at 8`: the width in bits, then the offset (in bytes for a layout, in bits for bits).
#[derive(Clone, Debug)]
pub struct LayoutField {
    pub name: Ident,
    pub width: i64,
    pub width_span: Span,
    pub offset: i64,
    pub offset_span: Span,
}

/// `interface Area { fn area(self) -> f64[m^2]; }`: methods a type must have to meet the
/// constraint `T: Area`. Each method's body is empty, spanning its `;`; `self` is of type `Self`.
#[derive(Clone, Debug)]
pub struct InterfaceDecl {
    pub public: bool,
    pub name: Ident,
    pub methods: Vec<FnDecl>,
    pub span: Span,
}

/// `fn Circle.area(self)`: the type a method is declared on, and that type's parameters as the
/// method names them (`fn Stack[T].top(self)`).
#[derive(Clone, Debug)]
pub struct Receiver {
    pub ty: Ident,
    pub type_params: Vec<TypeParamDecl>,
}

/// `import shapes.circle.{area, Circle};`: names from the module in `shapes/circle.anv`, a path
/// relative to the directory of the importing file.
#[derive(Clone, Debug)]
pub struct ImportDecl {
    pub path: Vec<Ident>,
    pub names: Vec<Ident>,
    pub span: Span,
}

impl ImportDecl {
    /// `shapes.circle`
    pub fn module(&self) -> String {
        self.path.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(".")
    }
    pub fn path_span(&self) -> Span {
        self.path[0].span.to(self.path.last().unwrap().span)
    }
}

/// `T: ordered + text` in `fn max[T: ordered + text]`: a type parameter and its constraints.
#[derive(Clone, Debug)]
pub struct TypeParamDecl {
    pub name: Ident,
    pub constraints: Vec<Ident>,
}

/// `unit m` declares a base unit; `unit N = kg*m/s^2` an alias.
#[derive(Clone, Debug)]
pub struct ConstDecl {
    pub public: bool,
    pub name: Ident,
    pub ty: TypeExpr,
    pub value: Expr,
    pub span: Span,
    /// `allow mutants "why"` lines written before it (the only allow a constant takes).
    pub allows: Vec<AllowDecl>,
}

/// `unit km = 1000 * m;` or `unit m;`
#[derive(Clone, Debug)]
pub struct UnitDecl {
    pub public: bool,
    pub name: Ident,
    pub def: Option<UnitExpr>,
    pub span: Span,
}

/// Product of unit names with signed exponents; `/` is already folded into negative exponents.
#[derive(Clone, Debug)]
pub struct UnitExpr {
    pub terms: Vec<(Ident, i32)>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct TypeExpr {
    pub kind: TypeKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum TypeKind {
    /// `f64[m/s]` carries a unit; `Option[i64]` carries type arguments; the parser decides by name.
    Named { name: Ident, unit: Option<UnitExpr>, args: Vec<TypeExpr> },
    /// `[T]`
    Array(Box<TypeExpr>),
    /// `(A, B)`: two or more types, a tuple's parts.
    Tuple(Vec<TypeExpr>),
    /// `fn(i64, str) -> bool uses io noalloc`: the type of a function value.
    Fn { params: Vec<TypeExpr>, ret: Option<Box<TypeExpr>>, uses: Vec<Ident>, noalloc: Option<Span> },
}

#[derive(Clone, Debug)]
pub struct StructDecl {
    pub public: bool,
    pub name: Ident,
    pub type_params: Vec<TypeParamDecl>,
    pub fields: Vec<(Ident, TypeExpr)>,
    pub span: Span,
}

/// `enum Shape { Circle(radius: f64[m]), Empty }`
#[derive(Clone, Debug)]
pub struct EnumDecl {
    pub public: bool,
    pub name: Ident,
    pub type_params: Vec<TypeParamDecl>,
    pub variants: Vec<VariantDecl>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct VariantDecl {
    pub name: Ident,
    pub fields: Vec<(Ident, TypeExpr)>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: Ident,
    pub ty: TypeExpr,
    /// `var name: T`: the `var` keyword. The caller hands over the only reference to the value, so
    /// the function may change it in place, in `noalloc` code too (SPEC, "Owned parameters").
    pub var: Option<Span>,
}

#[derive(Clone, Debug)]
pub struct FnDecl {
    pub public: bool,
    pub name: Ident,
    pub type_params: Vec<TypeParamDecl>,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    pub uses: Vec<Ident>,
    /// Span of the whole `uses io` clause, for removal fixes.
    pub uses_span: Option<Span>,
    /// Where `uses io` would be inserted.
    pub uses_insert: Span,
    /// `noalloc`: a promise, checked, that the function never allocates.
    pub noalloc: Option<Span>,
    /// `extern fn ...;`: implemented in C. Its body is empty, spanning the `;`.
    pub external: Option<Extern>,
    /// `export fn`: the `export` keyword. C and assembly call the function by its own name.
    pub export: Option<Span>,
    pub requires: Vec<Expr>,
    pub ensures: Vec<Expr>,
    /// `steps EXPR`: at most this many steps per call, checked by verify, not at run time.
    pub steps: Option<Expr>,
    /// `allocs EXPR`: at most this many bytes allocated per call, checked the same way.
    pub allocs: Option<Expr>,
    pub body: Block,
    pub span: Span,
    /// `allow LINT "reason"` lines written before `fn`.
    pub allows: Vec<AllowDecl>,
    /// `sample fn`: the `sample` keyword. The function makes valid values of the struct or enum it
    /// returns, for everything that generates values of that type.
    pub sample: Option<Span>,
    /// `sealed fn`: the `sealed` keyword. The function uses hardware (`hw`) inside a signature that
    /// does not carry it, so its callers need not declare it.
    pub sealed: Option<Span>,
    /// A method: its type. The first parameter is then `self`, of that type, and `type_params`
    /// starts with the receiver's.
    pub receiver: Option<Receiver>,
}

/// Where an extern function's C code is: a `.c` file named relative to the Anvil file, or the C
/// runtime when there is none.
#[derive(Clone, Debug)]
pub struct Extern {
    pub source: Option<(String, Span)>,
    /// The `extern` keyword.
    pub span: Span,
}

/// `allow untested "reason"`: switches one lint off for one function, saying why.
#[derive(Clone, Debug)]
pub struct AllowDecl {
    pub lint: Ident,
    /// `allow mutants at 25 "why"`: only the mutants starting at that column of the statement.
    pub at: Option<(usize, Span)>,
    /// The reason's pieces joined by a space: a long reason continues in strings on the lines after.
    pub reason: String,
    /// From the first piece to the last.
    pub reason_span: Span,
    /// Each piece of the reason, quotes included, as written.
    pub pieces: Vec<Span>,
    /// The whole declaration, for removal fixes.
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct TestDecl {
    pub name: String,
    pub name_span: Span,
    /// `for all xs: [i64], n: i64`: a property test over generated inputs; empty otherwise.
    pub inputs: Vec<Param>,
    /// For each input, `in lo..hi` when given: an `i64` drawn from that range.
    pub ranges: Vec<Option<(Expr, Expr)>>,
    pub uses: Vec<Ident>,
    pub uses_span: Option<Span>,
    pub uses_insert: Span,
    pub body: Block,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
    /// `allow mutants "why"` written before it.
    pub allows: Vec<AllowDecl>,
}

/// What `let x: T = e else why { ... };` does when `e` holds no value.
#[derive(Clone, Debug)]
pub struct LetElse {
    /// `why`: the error of a Result.
    pub binding: Option<Ident>,
    pub body: Block,
}

#[derive(Clone, Debug)]
pub enum StmtKind {
    Let {
        mutable: bool,
        kw_span: Span,
        name: Ident,
        ty: TypeExpr,
        init: Expr,
        otherwise: Option<LetElse>,
    },
    /// `let (a, b): (A, B) = value;`: each name takes its part of a tuple; with `else`, of the
    /// tuple an Option or a Result holds.
    LetParts {
        mutable: bool,
        kw_span: Span,
        names: Vec<Ident>,
        ty: TypeExpr,
        init: Expr,
        otherwise: Option<LetElse>,
    },
    /// `target = value;`, or `target = value else { ... };` with an Option or a Result whose value
    /// is assigned, the `else` taken as a `let ... else` takes it.
    Assign {
        target: Expr,
        value: Expr,
        otherwise: Option<LetElse>,
    },
    Expr(Expr),
    If {
        cond: Expr,
        then: Block,
        else_: Option<Box<Else>>,
    },
    While {
        cond: Expr,
        body: Block,
    },
    /// `for i in start..end`, or with `reversed`, `for i in (start..end).reversed()`: end - 1 down
    /// to start.
    For {
        var: Ident,
        start: Expr,
        end: Expr,
        body: Block,
        reversed: bool,
    },
    ForEach {
        var: Ident,
        /// `for (a, b) in xs`: the names of each element's parts (then `var` is `_`).
        parts: Vec<Ident>,
        iter: Expr,
        body: Block,
    },
    Match {
        scrutinee: Expr,
        arms: Vec<Arm>,
        span_end: Span,
    },
    Return(Option<Expr>),
    Break,
    Continue,
}

/// `Rect(width, height: h) => { ... }`, or `Red | Green => { ... }`
#[derive(Clone, Debug)]
pub struct Arm {
    pub variant: Ident,
    /// The other variants an arm with several handles, each with its own pattern; every one
    /// binds the same names, of the same types.
    pub also: Vec<Alt>,
    /// None for `Empty`; Some for `Circle(...)`.
    pub fields: Option<Vec<PatField>>,
    pub fields_span: Span,
    pub body: Block,
    pub span: Span,
}

/// One more variant of an arm: `| Index(n: _, end)`.
#[derive(Clone, Debug)]
pub struct Alt {
    pub variant: Ident,
    pub fields: Option<Vec<PatField>>,
    pub fields_span: Span,
}

/// `field` binds the field to its own name; `field: name` or `field: _` renames or ignores it.
#[derive(Clone, Debug)]
pub struct PatField {
    pub field: Ident,
    pub binding: Option<Ident>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum Else {
    Block(Block),
    If(Box<Stmt>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    /// `&`, `|`, `<<`, `>>` on i64.
    BitAnd,
    BitOr,
    Shl,
    Shr,
    /// `^`, which Anvil refuses in expressions (it means a power in units): `a.xor(b)`.
    Caret,
}

impl BinOp {
    pub fn text(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Rem => "%",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::And => "&&",
            BinOp::Or => "||",
            BinOp::BitAnd => "&",
            BinOp::BitOr => "|",
            BinOp::Shl => "<<",
            BinOp::Shr => ">>",
            BinOp::Caret => "^",
        }
    }
    pub fn is_comparison(self) -> bool {
        matches!(self, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
    /// `~x`: every bit of an i64 flipped.
    BitNot,
}

#[derive(Clone, Debug)]
pub struct Arg {
    pub name: Option<Ident>,
    pub value: Expr,
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Int(i64),
    Float(f64, Option<UnitExpr>),
    Bool(bool),
    Str(String),
    /// `b"..."`.
    Bytes(Vec<u8>),
    Name(Ident),
    Result,
    Field(Box<Expr>, Ident),
    Call {
        callee: Ident,
        args: Vec<Arg>,
    },
    Method {
        receiver: Box<Expr>,
        method: Ident,
        args: Vec<Arg>,
    },
    Index(Box<Expr>, Box<Expr>),
    /// `xs[from..to]`
    Slice(Box<Expr>, Box<Expr>, Box<Expr>),
    Array(Vec<Expr>),
    /// `(a, b)`: a tuple of two or more values.
    Tuple(Vec<Expr>),
    /// `[key: value, ...]`; `[:]` is the empty map.
    MapLit(Vec<(Expr, Expr)>),
    Interp(Vec<InterpPart>),
    Try(Box<Expr>),
    StructLit {
        name: Ident,
        fields: Vec<(Ident, Expr)>,
    },
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Paren(Box<Expr>),
    /// `if c { a } else { b }`: the value of one of them.
    If(Box<Expr>, Box<Expr>, Box<Expr>),
    /// `fn(x: i64) -> i64 { return x * k; }`: a function literal. Its name is empty, and it has
    /// no type parameters, contracts or allows.
    Lambda(Box<FnDecl>),
}

#[derive(Clone, Debug)]
pub enum InterpPart {
    Lit(String),
    Expr(Expr),
}
