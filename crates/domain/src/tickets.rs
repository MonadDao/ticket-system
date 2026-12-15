use std::{error::Error, fmt};

/// The lifecycle state of a ticket.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    /// A queue agent may close this ticket after authorization.
    Open,
    /// No further close may be committed.
    Closed,
}

/// A positive, monotonically increasing revision stored as a PostgreSQL `bigint`.
///
/// Use [`TicketVersion::try_from`] for untrusted form values and database rows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TicketVersion(i64);

impl TicketVersion {
    const INITIAL: Self = Self(1);

    /// Returns the revision for storage or transport.
    #[must_use]
    pub const fn get(self) -> i64 {
        self.0
    }

    fn next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

/// A supplied revision was zero or negative.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidTicketVersion;

impl fmt::Display for InvalidTicketVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ticket version must be positive")
    }
}

impl Error for InvalidTicketVersion {}

impl TryFrom<i64> for TicketVersion {
    type Error = InvalidTicketVersion;

    fn try_from(value: i64) -> Result<Self, Self::Error> {
        if value > 0 {
            Ok(Self(value))
        } else {
            Err(InvalidTicketVersion)
        }
    }
}

/// A rejected [`TicketState::close`] attempt. The ticket is unchanged on failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseError {
    /// The caller's revision does not match the current revision.
    StaleVersion,
    /// The revision matches but the ticket is already closed.
    AlreadyClosed,
    /// The next revision would overflow the database column.
    VersionExhausted,
}

impl fmt::Display for CloseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::StaleVersion => "ticket version does not match",
            Self::AlreadyClosed => "ticket is already closed",
            Self::VersionExhausted => "ticket version cannot be incremented",
        })
    }
}

impl Error for CloseError {}

/// The status and version change together.
///
/// ```
/// use ticket_domain::{Status, TicketState, TicketVersion};
/// let mut ticket = TicketState::open();
/// let expected = TicketVersion::try_from(1)?;
/// ticket.close(expected)?;
/// assert_eq!(ticket.status(), Status::Closed);
/// assert_eq!(ticket.version().get(), 2);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// Direct field assignment would bypass the version check.
///
/// ```compile_fail,E0616
/// use ticket_domain::{Status, TicketState};
/// let mut ticket = TicketState::open();
/// ticket.status = Status::Closed;
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
#[must_use]
pub struct TicketState {
    status: Status,
    version: TicketVersion,
}

impl TicketState {
    /// Creates an open ticket at revision one.
    pub const fn open() -> Self {
        Self {
            status: Status::Open,
            version: TicketVersion::INITIAL,
        }
    }

    /// Returns the current revision for optimistic concurrency control.
    #[must_use]
    pub const fn version(&self) -> TicketVersion {
        self.version
    }

    /// Returns the current lifecycle state.
    #[must_use]
    pub const fn status(&self) -> Status {
        self.status
    }

    /// Closes the ticket at the revision observed by the caller.
    ///
    /// # Errors
    ///
    /// Returns [`CloseError::StaleVersion`] before checking the status. A matching
    /// revision can still fail with [`CloseError::AlreadyClosed`] or
    /// [`CloseError::VersionExhausted`]. No failure mutates the ticket.
    ///
    /// ```compile_fail,E0308
    /// use ticket_domain::TicketState;
    /// let mut ticket = TicketState::open();
    /// let _result = ticket.close(1_i64);
    /// ```
    pub fn close(&mut self, expected_version: TicketVersion) -> Result<(), CloseError> {
        if self.version != expected_version {
            return Err(CloseError::StaleVersion);
        }
        match self.status {
            Status::Closed => Err(CloseError::AlreadyClosed),
            Status::Open => {
                self.version = self.version.next().ok_or(CloseError::VersionExhausted)?;
                self.status = Status::Closed;
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exhausted_version_leaves_state_unchanged() {
        let mut ticket = TicketState {
            status: Status::Open,
            version: TicketVersion(i64::MAX),
        };
        let before = ticket.clone();
        assert_eq!(
            ticket.close(ticket.version()),
            Err(CloseError::VersionExhausted)
        );
        assert_eq!(ticket, before);
    }
}
