//! MapScraper: extracts every asset a Source Engine / Garry's Mod map depends on.

pub mod crc32;
pub mod i18n;
mod i18n_catalog;
pub mod keys;
pub mod kv;
pub mod paths;
pub mod prefetch;
pub mod publish;
pub mod steam;
pub mod watch;
pub mod winshell;
pub mod mdl;
pub mod pcf;
pub mod vpk;
pub mod ui;
pub mod lzma;
pub mod bsp;
pub mod bsp_compress;
pub mod gma;
pub mod optimize;
pub mod vtf;
pub mod scraper;
pub mod scraper_util;
pub mod report;
pub mod cli;
pub mod cli_run;
pub mod gui;
