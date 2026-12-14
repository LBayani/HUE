//! Язык интерфейса: русский / English. Переключается на лету.
use std::sync::atomic::{AtomicBool, Ordering};
static EN: AtomicBool = AtomicBool::new(false);
pub fn en() -> bool { EN.load(Ordering::Relaxed) }
pub fn set_en(v: bool) { EN.store(v, Ordering::Relaxed) }
/// Строка на текущем языке.
pub fn tr(ru: &'static str, en_: &'static str) -> &'static str { if en() { en_ } else { ru } }
/// Язык системы русский/украинский/белорусский/казахский → русский интерфейс, иначе английский.
pub fn system_ru() -> bool {
    sys_locale::get_locale().map(|l| ["ru", "uk", "be", "kk"].iter().any(|p| l.to_ascii_lowercase().starts_with(p))).unwrap_or(true)
}
