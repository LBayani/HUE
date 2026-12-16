// Числовой код (матрицы 3×3, кривые по каналам) читается яснее с индексами; длинные типы — кортежи состояния UI.
#![allow(clippy::needless_range_loop, clippy::type_complexity)]
pub mod bright;
pub mod color;
pub mod export;
pub mod fit;
pub mod i18n;
pub mod mcp;
pub mod report;
pub mod sensor;
pub mod sim;
pub mod web;
#[cfg(windows)]
pub mod win;
#[cfg(windows)]
pub mod winbright;
