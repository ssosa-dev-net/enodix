//! Nothing that takes the workspace is called while it is held (#70).
//!
//! `Shell::hold_workspace` locks a `std::sync::Mutex`, which does not lock
//! twice on one thread: 0.8.0's system ssh tab held the guard and called
//! `local_start`, which locked it again, and the tab never opened while
//! every later workspace command waited for ever. Reading it
//! (`Shell::workspace`) waits for nothing since #494, but who holds it would
//! read it as it was before the change. This check reads the shell's own
//! source (every `.rs` file of `src-tauri/src` outside `tests`) and fails on
//! any such call, whether or not a test runs it.
//!
//! What it knows:
//! - The workspace is taken by a call of `hold_workspace()` or `workspace()`
//!   on the `Shell`: a value named `shell`, `self` in `impl Shell`, or
//!   `….state::<Shell>()`. Any other `….hold_workspace()`, and any other
//!   `….workspace()` but `profiles.workspace()` (the `Profiles`' borrowed
//!   workspace), fails the check, to be named so.
//! - A function takes the workspace if it does so itself or calls one that
//!   does (free functions by name, `Type::method`, and methods).
//! - The workspace is held after `let guard = shell.hold_workspace();` (also
//!   `….then(|| shell.hold_workspace())`) until the end of its block or
//!   `drop(guard)`; by a hold in a statement's temporaries
//!   (`shell.hold_workspace().as_ref()…`, the scrutinee of a `match`,
//!   `if let` or `while let`) for that whole statement; and inside the
//!   closure given to a function that calls it while holding it (`edit`,
//!   `relocate`, `with_profiles`…).
//!
//! Calls inside macros are read as far as their arguments parse as
//! expressions (`format!`, `eprintln!`…). A closure kept in a variable and
//! called later is not followed, nor is a guard that a function or a `match`
//! gives back (`host_made`, for `session_open`): taking the workspace then
//! panics in the tests that go that way (`HOLDING_WORKSPACE`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use proc_macro2::Span;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{
    Block, Expr, ExprCall, ExprClosure, ExprIf, ExprMacro, ExprMethodCall, ExprPath, FnArg,
    ImplItem, Item, Local, Macro, Pat, Signature, Stmt, StmtMacro, Token, Type,
};

/// What holds it.
pub const HOLD: &str = "Shell::hold_workspace";

/// What reads it.
const READ: &str = "Shell::workspace";

/// The methods of those two, called on something that is not the shell.
const TAKING: [&str; 2] = ["hold_workspace", "workspace"];

/// A function of the source, by its name (`read`, `Shell::open`).
struct Function {
    name: String,
    file: String,
    /// It is a command, and whether it is `async`.
    command: Option<bool>,
    /// The type of its `impl`, for `self`.
    owner: Option<String>,
    /// Its arguments' names, receiver left out.
    params: Vec<String>,
    /// Every name it binds (arguments, `let`, closures, patterns): a call
    /// or a path by one of these is not a function of the shell's.
    locals: BTreeSet<String>,
    /// Its arguments whose type names the shell (`&Shell`,
    /// `State<'_, Shell>`).
    shells: BTreeSet<String>,
    body: Block,
}

/// Whether the type `ty` names `Shell` (`&Shell`, `State<'_, Shell>`).
fn names_shell(ty: &Type) -> bool {
    quote_of(ty)
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|word| word == "Shell")
}

/// Every name bound by a pattern in what is visited.
#[derive(Default)]
struct Bindings(BTreeSet<String>);

impl<'ast> Visit<'ast> for Bindings {
    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        self.0.insert(pat.ident.to_string());
        visit::visit_pat_ident(self, pat);
    }

    fn visit_item(&mut self, _: &'ast Item) {}
}

/// A call made while the workspace is held.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Fault {
    file: String,
    line: usize,
    function: String,
    callee: String,
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}:{}: {} calls {} while it holds the workspace, and {} takes it again",
            self.file, self.line, self.function, self.callee, self.callee
        )
    }
}

/// What the source says.
#[derive(Default)]
pub struct Source {
    functions: Vec<Function>,
    /// Every `impl` type's methods, by method name.
    methods: BTreeMap<String, BTreeSet<String>>,
    /// The free functions' names.
    free: BTreeSet<String>,
    /// The module names (a call `files::x` is a call of the shell's `x`).
    modules: BTreeSet<String>,
}

impl Source {
    /// `files`: (file name, text).
    pub fn parse(files: &[(String, String)]) -> Self {
        let mut source = Self::default();
        for (file, text) in files {
            let parsed = syn::parse_file(text).unwrap_or_else(|error| panic!("{file}: {error}"));
            if let Some(module) = Path::new(file).file_stem().and_then(|stem| stem.to_str()) {
                source.modules.insert(module.to_owned());
            }
            source.add_items(file, &parsed.items);
        }
        source
    }

    fn add_items(&mut self, file: &str, items: &[Item]) {
        for item in items {
            match item {
                Item::Fn(function) => {
                    self.free.insert(function.sig.ident.to_string());
                    let command = function.attrs.iter().any(|attribute| {
                        let last = attribute.path().segments.last();
                        last.is_some_and(|last| last.ident == "command")
                    });
                    let command = command.then_some(function.sig.asyncness.is_some());
                    self.add(file, None, command, &function.sig, &function.block);
                }
                Item::Impl(block) => {
                    let Type::Path(owner) = &*block.self_ty else {
                        continue;
                    };
                    let Some(owner) = owner.path.segments.last() else {
                        continue;
                    };
                    let owner = owner.ident.to_string();
                    for item in &block.items {
                        if let ImplItem::Fn(method) = item {
                            self.methods
                                .entry(method.sig.ident.to_string())
                                .or_default()
                                .insert(owner.clone());
                            self.add(file, Some(&owner), None, &method.sig, &method.block);
                        }
                    }
                }
                Item::Mod(module) => {
                    if let Some((_, items)) = &module.content {
                        self.modules.insert(module.ident.to_string());
                        self.add_items(file, items);
                    }
                }
                _ => {}
            }
        }
    }

    fn add(
        &mut self,
        file: &str,
        owner: Option<&str>,
        command: Option<bool>,
        signature: &Signature,
        body: &Block,
    ) {
        let name = match owner {
            Some(owner) => format!("{owner}::{}", signature.ident),
            None => signature.ident.to_string(),
        };
        let params = signature
            .inputs
            .iter()
            .filter_map(|input| match input {
                FnArg::Typed(typed) => Some(match &*typed.pat {
                    Pat::Ident(ident) => ident.ident.to_string(),
                    _ => String::new(),
                }),
                FnArg::Receiver(_) => None,
            })
            .collect();
        let shells = signature
            .inputs
            .iter()
            .filter_map(|input| match input {
                FnArg::Typed(typed) if names_shell(&typed.ty) => match &*typed.pat {
                    Pat::Ident(ident) => Some(ident.ident.to_string()),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        let mut bindings = Bindings::default();
        bindings.visit_signature(signature);
        bindings.visit_block(body);
        self.functions.push(Function {
            name,
            file: file.to_owned(),
            command,
            owner: owner.map(str::to_owned),
            params,
            locals: bindings.0,
            shells,
            body: body.clone(),
        });
    }

    /// The commands, each with whether it is `async`.
    pub fn commands(&self) -> BTreeMap<String, bool> {
        self.functions
            .iter()
            .filter_map(|function| Some((function.name.clone(), function.command?)))
            .collect()
    }

    /// The functions that call `called`, themselves or through others, and
    /// `called` itself.
    pub fn callers_of(&self, called: &str) -> BTreeSet<String> {
        self.check_taking(&[called]).lockers
    }

    /// What the source's functions do with the workspace: which ones take
    /// it, which closures run while it is held, and every call made then.
    fn check(&self) -> Checked {
        self.check_taking(&[HOLD, READ])
    }

    /// [`Self::check`], where only calling one of `taking` takes it.
    fn check_taking(&self, taking: &[&str]) -> Checked {
        let mut checked = Checked {
            lockers: taking.iter().map(|&taking| taking.to_owned()).collect(),
            ..Checked::default()
        };
        // Until nothing changes: a function that calls a locker locks; a
        // function that calls its closure holding the lock runs it under
        // the lock.
        loop {
            let mut changed = false;
            for function in &self.functions {
                let Scan {
                    locks, held_params, ..
                } = Scan::run(self, &checked, function);
                if locks && checked.lockers.insert(function.name.clone()) {
                    changed = true;
                }
                if !held_params.is_empty() {
                    let held = checked.under_lock.entry(function.name.clone()).or_default();
                    for param in held_params {
                        changed |= held.insert(param);
                    }
                }
            }
            if !changed {
                break;
            }
        }
        for function in &self.functions {
            let Scan {
                faults, unknown, ..
            } = Scan::run(self, &checked, function);
            checked.faults.extend(faults);
            checked.unknown.extend(unknown);
        }
        checked.faults.sort();
        checked.faults.dedup();
        checked
    }
}

#[derive(Default)]
struct Checked {
    /// The functions that take the workspace, the two that do so themselves
    /// included.
    lockers: BTreeSet<String>,
    /// For each function that runs some of its arguments holding the lock,
    /// their positions.
    under_lock: BTreeMap<String, BTreeSet<usize>>,
    /// Every call made holding it of a function that takes it.
    faults: Vec<Fault>,
    /// [`TAKING`] called on something this check cannot tell is the shell.
    unknown: Vec<String>,
}

/// One function's body, read statement by statement.
struct Scan<'a> {
    source: &'a Source,
    checked: &'a Checked,
    function: &'a Function,
    /// The workspace is held here.
    held: bool,
    /// Locks this statement may take without fault: its own temporary.
    own: usize,
    /// It calls a function that locks.
    locks: bool,
    /// Its arguments it calls holding the lock, by position.
    held_params: BTreeSet<usize>,
    /// The names that are the shell here: `shell`, its arguments typed
    /// so, and what is bound to the shell (`let me: &Shell = …`,
    /// `let me = &shell`).
    shells: BTreeSet<String>,
    faults: Vec<Fault>,
    unknown: Vec<String>,
}

impl<'a> Scan<'a> {
    fn run(source: &'a Source, checked: &'a Checked, function: &'a Function) -> Self {
        let mut scan = Self {
            source,
            checked,
            function,
            held: false,
            own: 0,
            locks: false,
            held_params: BTreeSet::new(),
            shells: std::iter::once("shell".to_owned())
                .chain(function.shells.iter().cloned())
                .collect(),
            faults: Vec::new(),
            unknown: Vec::new(),
        };
        scan.visit_block(&function.body);
        scan
    }

    /// Visits `visit` holding the lock if it is held already or `scope`
    /// takes it in its temporaries, which then last for all of it.
    fn scoped(&mut self, scope: &dyn Fn(&mut TopLocks), visit: impl FnOnce(&mut Self)) {
        let mut top = TopLocks {
            scan: self,
            count: 0,
        };
        scope(&mut top);
        let taken = top.count;
        let (held, own) = (self.held, self.own);
        if taken > 0 {
            // The first of its locks is its own (unless it is held
            // already); any more lock again.
            self.own = usize::from(!held);
            self.held = true;
        }
        visit(self);
        (self.held, self.own) = (held, own);
    }

    /// Visits a block of its own (a closure's, a branch's): its locks are
    /// not the enclosing statement's.
    fn nested(&mut self, visit: impl FnOnce(&mut Self)) {
        let own = std::mem::replace(&mut self.own, 0);
        visit(self);
        self.own = own;
    }

    /// The functions a call of `func` may be.
    fn callees_of_path(&self, path: &ExprPath) -> Vec<String> {
        let segments: Vec<String> = path
            .path
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect();
        let Some(last) = segments.last() else {
            return Vec::new();
        };
        let first = segments[0].as_str();
        match segments.len() {
            1 if self.function.locals.contains(last) => Vec::new(),
            1 if self.source.free.contains(last) => vec![last.clone()],
            1 => Vec::new(),
            _ if ["crate", "super", "self"].contains(&first)
                || self.source.modules.contains(first) =>
            {
                if segments.len() >= 2 && self.is_type(&segments[segments.len() - 2]) {
                    vec![format!("{}::{last}", segments[segments.len() - 2])]
                } else {
                    vec![last.clone()]
                }
            }
            _ => {
                let owner = &segments[segments.len() - 2];
                let owner = match (owner.as_str(), &self.function.owner) {
                    ("Self", Some(own)) => own.clone(),
                    _ => owner.clone(),
                };
                vec![format!("{owner}::{last}")]
            }
        }
    }

    fn is_type(&self, name: &str) -> bool {
        self.source
            .methods
            .values()
            .any(|owners| owners.contains(name))
    }

    /// Whether `receiver` is the shell.
    fn is_shell(&self, receiver: &Expr) -> bool {
        match receiver {
            Expr::Paren(inner) => self.is_shell(&inner.expr),
            Expr::Reference(inner) => self.is_shell(&inner.expr),
            Expr::Unary(inner) => self.is_shell(&inner.expr),
            Expr::Path(path) => {
                let Some(name) = path.path.get_ident() else {
                    return false;
                };
                self.shells.contains(&name.to_string())
                    || (name == "self" && self.function.owner.as_deref() == Some("Shell"))
            }
            // `app.shell`, `self.shell`.
            Expr::Field(field) => quote_of(&field.member) == "shell",
            Expr::MethodCall(call) => match call.method.to_string().as_str() {
                "state" | "try_state" => call
                    .turbofish
                    .as_ref()
                    .is_some_and(|turbofish| quote_of(&turbofish.args).replace(' ', "") == "Shell"),
                // The same shell, by another way.
                "clone" | "inner" | "as_ref" | "deref" => {
                    call.args.is_empty() && self.is_shell(&call.receiver)
                }
                _ => false,
            },
            _ => false,
        }
    }

    /// Notes a name bound to the shell: `let me: &Shell = …;` or
    /// `let me = &shell;`.
    fn note_shell_binding(&mut self, local: &Local) {
        let (pat, typed) = match &local.pat {
            Pat::Type(typed) => (&*typed.pat, names_shell(&typed.ty)),
            other => (other, false),
        };
        let Pat::Ident(ident) = pat else {
            return;
        };
        let from_shell = local
            .init
            .as_ref()
            .is_some_and(|init| init.diverge.is_none() && self.is_shell(&init.expr));
        if typed || from_shell {
            self.shells.insert(ident.ident.to_string());
        }
    }

    /// The functions a method call may be.
    fn callees_of_method(&mut self, call: &ExprMethodCall) -> Vec<String> {
        let method = call.method.to_string();
        if self.is_shell(&call.receiver) {
            return vec![format!("Shell::{method}")];
        }
        if TAKING.contains(&method.as_str()) && call.args.is_empty() {
            let receiver = quote_of(&call.receiver);
            if method != "workspace" || receiver != "profiles" {
                self.unknown.push(format!(
                    "{}: {}: `{receiver}.{method}()`",
                    self.function.file, self.function.name
                ));
            }
            return Vec::new();
        }
        // A method of the shell's that locks, called on a name this check
        // cannot tell is the shell (`me.open(…)`): it may be the shell.
        // A chain (`OpenOptions::new()….open(…)`, `files.browsers.open(…)`)
        // is taken for what it names.
        let named = matches!(&*call.receiver, Expr::Path(path) if path.path.get_ident().is_some());
        if named && self.checked.lockers.contains(&format!("Shell::{method}")) {
            self.unknown.push(format!(
                "{}: {}: `{}.{method}(…)`",
                self.function.file,
                self.function.name,
                quote_of(&call.receiver)
            ));
        }
        self.source
            .methods
            .get(&method)
            .map(|owners| {
                owners
                    .iter()
                    .filter(|owner| *owner != "Shell")
                    .map(|owner| format!("{owner}::{method}"))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A call of one of `callees` at `span`, with `args`.
    fn call(&mut self, callees: &[String], span: Span, args: &Punctuated<Expr, Token![,]>) {
        let locker = callees
            .iter()
            .find(|callee| self.checked.lockers.contains(*callee));
        if let Some(callee) = locker {
            self.locks = true;
            if self.held {
                if callee == HOLD && self.own > 0 {
                    self.own -= 1;
                } else {
                    self.faults.push(Fault {
                        file: self.function.file.clone(),
                        line: span.start().line,
                        function: self.function.name.clone(),
                        callee: callee.clone(),
                    });
                }
            }
        }
        let under: BTreeSet<usize> = callees
            .iter()
            .filter_map(|callee| self.checked.under_lock.get(callee))
            .flatten()
            .copied()
            .collect();
        for (index, arg) in args.iter().enumerate() {
            if under.contains(&index) {
                let held = std::mem::replace(&mut self.held, true);
                self.visit_expr(arg);
                self.held = held;
            } else {
                self.visit_expr(arg);
            }
        }
    }

    /// The statement `drop(name);`: the name.
    fn dropped(stmt: &Stmt) -> Option<String> {
        let Stmt::Expr(Expr::Call(call), _) = stmt else {
            return None;
        };
        let Expr::Path(func) = &*call.func else {
            return None;
        };
        let last = func.path.segments.last()?;
        if last.ident != "drop" || call.args.len() != 1 {
            return None;
        }
        match &call.args[0] {
            Expr::Path(arg) => arg.path.get_ident().map(ToString::to_string),
            _ => None,
        }
    }

    /// The statement `let guard = shell.hold_workspace();`, or the same given
    /// to `.then(|| …)`: the guard's name.
    fn guard_bound(&self, local: &Local) -> Option<String> {
        let init = local.init.as_ref()?;
        if init.diverge.is_some() {
            return None;
        }
        let Expr::MethodCall(call) = &*init.expr else {
            return None;
        };
        let mut call = call;
        if let (true, Some(Expr::Closure(closure))) = (call.method == "then", call.args.first()) {
            let Expr::MethodCall(held) = &*closure.body else {
                return None;
            };
            call = held;
        }
        if call.method != "hold_workspace"
            || !call.args.is_empty()
            || !self.is_shell(&call.receiver)
        {
            return None;
        }
        match &local.pat {
            Pat::Ident(ident) => Some(ident.ident.to_string()),
            Pat::Type(typed) => match &*typed.pat {
                Pat::Ident(ident) => Some(ident.ident.to_string()),
                _ => None,
            },
            // `let _ = …` lets it go at once.
            _ => None,
        }
    }

    /// The arguments of `mac` as expressions, where they parse as such.
    fn macro_args(mac: &Macro) -> Vec<Expr> {
        mac.parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated)
            .map(|args| args.into_iter().collect())
            .unwrap_or_default()
    }
}

impl<'ast> Visit<'ast> for Scan<'_> {
    fn visit_block(&mut self, block: &'ast Block) {
        self.nested(|scan| {
            let held = scan.held;
            let mut guards: Vec<String> = Vec::new();
            for stmt in &block.stmts {
                scan.held = held || !guards.is_empty();
                if let Some(name) = Self::dropped(stmt) {
                    if let Some(at) = guards.iter().rposition(|guard| *guard == name) {
                        guards.remove(at);
                        continue;
                    }
                }
                if let Stmt::Local(local) = stmt {
                    if let Some(name) = scan.guard_bound(local) {
                        // Its lock is a fault if the workspace is held.
                        scan.visit_local(local);
                        guards.push(name);
                        continue;
                    }
                }
                scan.scoped(&|top| top.visit_stmt(stmt), |scan| scan.visit_stmt(stmt));
            }
            scan.held = held;
        });
    }

    fn visit_item(&mut self, _: &'ast Item) {
        // A function inside a function is a function of its own.
    }

    fn visit_local(&mut self, local: &'ast Local) {
        visit::visit_local(self, local);
        self.note_shell_binding(local);
    }

    fn visit_expr_closure(&mut self, closure: &'ast ExprClosure) {
        self.nested(|scan| {
            let body = &*closure.body;
            scan.scoped(&|top| top.visit_expr(body), |scan| scan.visit_expr(body));
        });
    }

    fn visit_expr_if(&mut self, expr: &'ast ExprIf) {
        let cond = &*expr.cond;
        if contains_let(cond) {
            // `if let`: the scrutinee's temporaries last for both branches.
            self.scoped(&|top| top.visit_expr(cond), |scan| {
                scan.visit_expr(cond);
                scan.visit_block(&expr.then_branch);
                if let Some((_, other)) = &expr.else_branch {
                    scan.nested(|scan| scan.visit_expr(other));
                }
            });
        } else {
            // A condition's temporaries go before either branch runs.
            self.scoped(&|top| top.visit_expr(cond), |scan| scan.visit_expr(cond));
            self.visit_block(&expr.then_branch);
            if let Some((_, other)) = &expr.else_branch {
                self.nested(|scan| scan.visit_expr(other));
            }
        }
    }

    fn visit_expr_call(&mut self, call: &'ast ExprCall) {
        let callees = match &*call.func {
            Expr::Path(path) => {
                // One of its own arguments, called holding the lock.
                if let Some(name) = path.path.get_ident() {
                    if self.held {
                        if let Some(index) =
                            self.function.params.iter().position(|param| name == param)
                        {
                            self.held_params.insert(index);
                        }
                    }
                }
                self.callees_of_path(path)
            }
            other => {
                self.visit_expr(other);
                Vec::new()
            }
        };
        self.call(&callees, call.span(), &call.args);
    }

    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        self.visit_expr(&call.receiver);
        let callees = self.callees_of_method(call);
        self.call(&callees, call.method.span(), &call.args);
    }

    fn visit_expr_path(&mut self, path: &'ast ExprPath) {
        // A function passed by name (`.map(local_start)`) runs where it
        // is passed.
        let callees = self.callees_of_path(path);
        if !callees.is_empty() {
            self.call(&callees, path.span(), &Punctuated::new());
        }
    }

    fn visit_expr_macro(&mut self, expr: &'ast ExprMacro) {
        for arg in Self::macro_args(&expr.mac) {
            self.visit_expr(&arg);
        }
    }

    fn visit_stmt_macro(&mut self, stmt: &'ast StmtMacro) {
        for arg in Self::macro_args(&stmt.mac) {
            self.visit_expr(&arg);
        }
    }
}

/// Counts the locks a statement takes in its own temporaries: not those
/// of the blocks, closures and branches inside it.
struct TopLocks<'s, 'a> {
    scan: &'s Scan<'a>,
    count: usize,
}

impl<'ast> Visit<'ast> for TopLocks<'_, '_> {
    fn visit_block(&mut self, _: &'ast Block) {}

    fn visit_expr_closure(&mut self, _: &'ast ExprClosure) {}

    fn visit_item(&mut self, _: &'ast Item) {}

    fn visit_expr_if(&mut self, expr: &'ast ExprIf) {
        // An `if let`'s scrutinee is the `if`'s own, handled there.
        let _ = expr;
    }

    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        if call.method == "hold_workspace"
            && call.args.is_empty()
            && self.scan.is_shell(&call.receiver)
        {
            self.count += 1;
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_macro(&mut self, expr: &'ast ExprMacro) {
        for arg in Scan::macro_args(&expr.mac) {
            self.visit_expr(&arg);
        }
    }

    fn visit_stmt_macro(&mut self, stmt: &'ast StmtMacro) {
        for arg in Scan::macro_args(&stmt.mac) {
            self.visit_expr(&arg);
        }
    }
}

fn contains_let(expr: &Expr) -> bool {
    match expr {
        Expr::Let(_) => true,
        Expr::Binary(binary) => contains_let(&binary.left) || contains_let(&binary.right),
        Expr::Paren(inner) => contains_let(&inner.expr),
        _ => false,
    }
}

fn quote_of(tokens: &impl quote::ToTokens) -> String {
    tokens.to_token_stream().to_string()
}

/// The shell's source files, outside its tests.
pub fn shell_sources() -> Vec<(String, String)> {
    fn walk(folder: &Path, root: &Path, files: &mut Vec<(String, String)>) {
        let mut entries: Vec<PathBuf> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                if path.file_name().is_some_and(|name| name != "tests") {
                    walk(&path, root, files);
                }
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let name = path.strip_prefix(root).unwrap().display().to_string();
                files.push((name, fs::read_to_string(&path).unwrap()));
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    walk(&root, &root, &mut files);
    files
}

fn check(files: &[(&str, &str)]) -> Checked {
    let files: Vec<(String, String)> = files
        .iter()
        .map(|(name, text)| ((*name).to_owned(), (*text).to_owned()))
        .collect();
    Source::parse(&files).check()
}

/// Who calls what holding the lock, by caller.
fn callees(checked: &Checked) -> Vec<(String, String)> {
    let mut callees: Vec<(String, String)> = checked
        .faults
        .iter()
        .map(|fault| (fault.function.clone(), fault.callee.clone()))
        .collect();
    callees.sort();
    callees
}

#[test]
fn the_shell_never_takes_the_workspace_while_it_holds_it() {
    let checked = Source::parse(&shell_sources()).check();
    assert!(
        checked.unknown.is_empty(),
        "cannot tell whether these take the workspace; call the shell `shell`:\n{}",
        checked.unknown.join("\n")
    );
    let faults: Vec<String> = checked.faults.iter().map(ToString::to_string).collect();
    assert!(faults.is_empty(), "\n{}", faults.join("\n"));
    // The check sees what it must: helpers that take it, and helpers that
    // run their closure holding it.
    for locker in [
        "local_start",
        "read",
        "read_of",
        "edit",
        "with_profiles",
        "host_made",
        "Shell::open",
    ] {
        assert!(
            checked.lockers.contains(locker),
            "{locker} takes the workspace"
        );
    }
    for (helper, closure) in [
        ("edit", 2),
        ("edit_adding_host", 2),
        ("relocate", 2),
        ("with_profiles", 2),
    ] {
        assert!(
            checked
                .under_lock
                .get(helper)
                .is_some_and(|held| held.contains(&closure)),
            "{helper} runs its closure holding the workspace"
        );
    }
}

/// `local_start` as the shell has it: it reads the workspace.
const LOCAL_START: &str = r#"
fn local_start(shell: &Shell, python: &PythonSetup) -> (Option<PathBuf>, Vec<(String, String)>) {
    let root = shell
        .workspace()
        .as_ref()
        .map(|workspace| workspace.root().to_path_buf());
    (local_start_folder(root.as_deref()), Vec::new())
}

fn edit<T>(shell: &Shell, change: impl FnOnce(&mut Workspace) -> T) -> Result<T, String> {
    let mut guard = shell.hold_workspace();
    let workspace = guard.as_mut().ok_or("no workspace is open")?;
    Ok(change(workspace))
}
"#;

fn with_local_start(body: &str) -> Checked {
    check(&[("lib.rs", LOCAL_START), ("session.rs", body)])
}

#[test]
fn the_system_ssh_tab_of_0_8_0_is_caught() {
    // The arm of `session_open` as 0.8.0 had it.
    let checked = with_local_start(
        r#"
        async fn session_open(shell: State<'_, Shell>, python: State<'_, PythonSetup>) {
            let client = ask_client_algorithms(None).await;
            let guard = shell.hold_workspace();
            let workspace = guard.as_ref().ok_or("no workspace is open")?;
            let (folder, environment) = local_start(&shell, &python);
        }
        "#,
    );
    assert_eq!(
        callees(&checked),
        [("session_open".to_owned(), "local_start".to_owned())]
    );
    assert_eq!(checked.faults[0].file, "session.rs");
    assert_eq!(checked.faults[0].line, 6);
}

#[test]
fn the_same_arm_as_fixed_passes() {
    let checked = with_local_start(
        r#"
        async fn session_open(shell: State<'_, Shell>, python: State<'_, PythonSetup>) {
            let (folder, environment) = local_start(&shell, &python);
            let guard = shell.hold_workspace();
            let workspace = guard.as_ref().ok_or("no workspace is open")?;
        }
        "#,
    );
    assert_eq!(callees(&checked), []);
}

#[test]
fn a_guard_let_go_or_ended_with_its_block_holds_nothing() {
    let checked = with_local_start(
        r#"
        fn dropped(shell: &Shell, python: &PythonSetup) {
            let guard = shell.hold_workspace();
            let id = guard.as_ref().map(|w| w.id());
            drop(guard);
            local_start(shell, python);
        }
        fn dropped_if_held(shell: &Shell, python: &PythonSetup, host: bool) {
            let guard = host.then(|| shell.hold_workspace());
            drop(guard);
            local_start(shell, python);
        }
        fn in_a_block(shell: &Shell, python: &PythonSetup) {
            let id = {
                let guard = shell.hold_workspace();
                guard.as_ref().map(|w| w.id())
            };
            local_start(shell, python);
        }
        fn a_condition(shell: &Shell, python: &PythonSetup) {
            if shell.hold_workspace().is_some() {
                local_start(shell, python);
            }
        }
        "#,
    );
    assert_eq!(callees(&checked), []);
}

#[test]
fn a_lock_in_a_statements_temporaries_holds_it_for_the_statement() {
    let checked = with_local_start(
        r#"
        fn if_let(shell: &Shell, python: &PythonSetup) {
            if let Some(workspace) = shell.hold_workspace().as_ref() {
                local_start(shell, python);
            }
        }
        fn if_asked(shell: &Shell, python: &PythonSetup, host: bool) {
            let guard = host.then(|| shell.hold_workspace());
            local_start(shell, python);
        }
        fn matched(shell: &Shell, python: &PythonSetup) {
            match shell.hold_workspace().as_ref() {
                Some(_) => local_start(shell, python),
                None => (Vec::new(), None),
            };
        }
        fn mapped(shell: &Shell, python: &PythonSetup) {
            let found = shell.hold_workspace().as_ref().map(|_| local_start(shell, python));
        }
        fn twice(shell: &Shell) {
            compare(shell.hold_workspace().as_ref(), shell.hold_workspace().as_ref());
        }
        "#,
    );
    assert_eq!(
        callees(&checked),
        [
            ("if_asked".to_owned(), "local_start".to_owned()),
            ("if_let".to_owned(), "local_start".to_owned()),
            ("mapped".to_owned(), "local_start".to_owned()),
            ("matched".to_owned(), "local_start".to_owned()),
            ("twice".to_owned(), "Shell::hold_workspace".to_owned()),
        ]
    );
}

#[test]
fn a_closure_run_under_the_lock_and_helpers_of_helpers_are_followed() {
    let checked = with_local_start(
        r#"
        fn start_here(shell: &Shell, python: &PythonSetup) -> PathBuf {
            local_start(shell, python).0.unwrap()
        }
        fn in_a_closure(shell: &Shell, python: &PythonSetup) {
            edit(shell, |workspace| start_here(shell, python));
        }
        fn passed_by_name(shell: &Shell) {
            let guard = shell.hold_workspace();
            let names = guard.iter().map(start_here);
        }
        fn in_a_macro(shell: &Shell, python: &PythonSetup) {
            let guard = shell.hold_workspace();
            eprintln!("{:?}", start_here(shell, python));
        }
        fn by_state(app: &AppHandle, python: &PythonSetup) {
            let guard = app.state::<Shell>().hold_workspace();
            start_here(&app.state::<Shell>(), python);
        }
        "#,
    );
    assert_eq!(
        callees(&checked),
        [
            ("by_state".to_owned(), "start_here".to_owned()),
            ("in_a_closure".to_owned(), "start_here".to_owned()),
            ("in_a_macro".to_owned(), "start_here".to_owned()),
            ("passed_by_name".to_owned(), "start_here".to_owned()),
        ]
    );
}

/// A method of the shell's that takes the workspace for a moment.
const ROOT_NOW: &str = r#"
impl Shell {
    fn root_now(&self) -> Option<PathBuf> {
        self.hold_workspace()
            .as_ref()
            .map(|workspace| workspace.root().to_path_buf())
    }
}
"#;

#[test]
fn the_shell_by_another_name_is_the_shell() {
    let checked = check(&[
        ("lib.rs", ROOT_NOW),
        (
            "session.rs",
            r#"
            fn typed(shell: State<'_, Shell>) {
                let guard = shell.hold_workspace();
                let me: &Shell = &shell;
                let _root = me.root_now();
            }

            fn bound(shell: State<'_, Shell>) {
                let guard = shell.hold_workspace();
                let me = &shell;
                let _root = me.root_now();
            }

            fn argument(held: &Shell) {
                let guard = held.hold_workspace();
                let _root = held.root_now();
            }

            fn cloned(app: &AppHandle) {
                let shell = app.state::<Shell>();
                let again = shell.inner().clone();
                let guard = again.hold_workspace();
                let _root = again.root_now();
            }

            fn field(app: &App) {
                let guard = app.shell.hold_workspace();
                let _root = app.shell.root_now();
            }
            "#,
        ),
    ]);
    assert!(checked.unknown.is_empty(), "{:?}", checked.unknown);
    assert_eq!(
        callees(&checked),
        [
            ("argument".to_owned(), "Shell::root_now".to_owned()),
            ("bound".to_owned(), "Shell::root_now".to_owned()),
            ("cloned".to_owned(), "Shell::root_now".to_owned()),
            ("field".to_owned(), "Shell::root_now".to_owned()),
            ("typed".to_owned(), "Shell::root_now".to_owned()),
        ]
    );
}

#[test]
fn a_lock_this_check_cannot_name_fails_it() {
    let checked = check(&[
        ("lib.rs", ROOT_NOW),
        (
            "session.rs",
            r#"
            fn other(held: &Thing, profiles: &Profiles<'_>) {
                let mine = profiles.workspace();
                let guard = held.hold_workspace();
                let _root = held.root_now();
                // A chain names what it is: not the shell.
                let _file = OpenOptions::new().append(true).open(path);
            }
            "#,
        ),
    ]);
    assert_eq!(
        checked.unknown,
        [
            "session.rs: other: `held.hold_workspace()`",
            "session.rs: other: `held.root_now(…)`",
        ]
    );
}
