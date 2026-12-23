use std::net::SocketAddrV4;

/// The program that listens on the port of the game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Listener {
    /// None.
    Nobody,
    /// One of another Windows user, or Windows does not say of whom.
    OtherUser,
    /// One of this user, with its file version if it could be read.
    Program(Option<String>),
}

/// What the bridge asks the operating system.
pub trait Host: Send + Sync + 'static {
    /// Who listens on this port of `127.0.0.1`.
    fn listener(&self, port: u16) -> Listener;

    /// Whether the program that holds the end `theirs` of an open connection with `ours` belongs to
    /// this user. `false` if there is no such connection or Windows does not say.
    fn is_same_user(&self, theirs: SocketAddrV4, ours: SocketAddrV4) -> bool;
}
