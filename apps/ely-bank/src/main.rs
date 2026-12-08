// Release builds open no console on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod import;
mod pdf;
mod questions;
mod store;

use ely_platform::AppId;

fn main() {
    ely_ui::run(AppId::Bank, |_, _| {}, app::open, None);
}
