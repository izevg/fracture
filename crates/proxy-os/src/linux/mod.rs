mod command;
mod route;

#[cfg_attr(not(target_os = "linux"), allow(unused_imports))]
pub use command::RealCommandRunner;
#[cfg_attr(not(target_os = "linux"), allow(unused_imports))]
pub use route::LinuxTunnelRouteAdapter;

#[cfg(all(target_os = "linux", feature = "gnome-session"))]
pub mod gnome;
