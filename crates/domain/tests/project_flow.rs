//! Check every project step independently of the chat and API authorization layers.
use ticket_domain::{CloseError, ProjectAction, Status, TicketState};

#[test]
fn only_the_ordered_path_can_complete_project_work() {
    let mut state = TicketState::submit();
    for (action, before, after) in [
        (
            ProjectAction::Approve,
            Status::PendingReview,
            Status::AwaitingIssue,
        ),
        (
            ProjectAction::LinkIssue,
            Status::AwaitingIssue,
            Status::InProgress,
        ),
        (ProjectAction::Finish, Status::InProgress, Status::Closed),
    ] {
        let version = state.version();
        let initial = state.clone();
        assert_eq!(state.status(), before);
        assert_eq!(state.close(version), Err(CloseError::WrongStage));
        assert_eq!(state, initial);
        assert_eq!(state.transition(action, version), Ok(()));
        assert_eq!(state.version().get(), version.get() + 1);
        assert_eq!(state.status(), after);
        assert_eq!(
            state.transition(action, version),
            Err(CloseError::StaleVersion)
        );
    }
}

#[test]
fn a_rejection_cannot_be_executed_or_published() {
    let mut state = TicketState::submit();
    assert_eq!(
        state.transition(ProjectAction::Reject, state.version()),
        Ok(())
    );
    let terminal = state.clone();
    for operation in [
        ProjectAction::Approve,
        ProjectAction::ApproveDirect,
        ProjectAction::LinkIssue,
        ProjectAction::Finish,
    ] {
        assert_eq!(
            state.transition(operation, state.version()),
            Err(CloseError::WrongStage)
        );
        assert_eq!(state, terminal);
    }
}

#[test]
fn direct_assignment_still_requires_review_and_cannot_link_an_issue() {
    let mut state = TicketState::submit();
    let version = state.version();
    assert_eq!(
        state.transition(ProjectAction::Finish, version),
        Err(CloseError::WrongStage)
    );
    assert_eq!(
        state.transition(ProjectAction::ApproveDirect, version),
        Ok(())
    );
    assert_eq!(state.status(), Status::InProgress);
    assert_eq!(state.version().get(), 2);
    assert_eq!(
        state.transition(ProjectAction::LinkIssue, state.version()),
        Err(CloseError::WrongStage)
    );
    assert_eq!(
        state.transition(ProjectAction::Finish, state.version()),
        Ok(())
    );
    assert_eq!(state.status(), Status::Closed);
}
