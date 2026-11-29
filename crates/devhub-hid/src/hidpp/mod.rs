//! Logicool (Logitech) HID++ 2.0 マウス。通信路 (`link.rs`) とオンボードプロファイルの
//! コーデック (`profile.rs`) を先に入れる — 使うのはドライバ本体 (次の変更)。
#![allow(dead_code)]

mod link;
mod profile;
