//! Provides the fitness tests: rules that hold over the whole repository rather than
//! one behaviour — the form of every file, the one way git is started, what a public
//! repository may hold, the shipped configs that must agree, and where a unit test
//! may live — to support changes by any agent so that a rule the project keeps is
//! checked on every run, not remembered.

mod repository;
mod shipped;
#[allow(dead_code)]
#[path = "../support/mod.rs"]
mod support;
