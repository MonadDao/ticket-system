use super::*;
use crate::{Connection, Installation};
use std::cell::{Cell, RefCell};
use ticket_application::{
    BotId, Incoming, MemberId, OrganizationProfile, Platform, ProjectRole, QueueId,
};

struct Fake {
    private: bool,
    issues: Value,
    decision: Value,
    created: RefCell<Vec<Value>>,
    lost_response: bool,
    reads: Cell<usize>,
    models: RefCell<Vec<Option<ModelName>>>,
}

impl Fake {
    fn with(decision: Value) -> Self {
        Self {
            private: true,
            issues: json!([{"number":91,"title":"登录失败","pull_request":{}},{"number":8,"title":"无法登录","state":"closed"}]),
            decision,
            created: RefCell::new(Vec::new()),
            lost_response: false,
            reads: Cell::new(0),
            models: RefCell::new(Vec::new()),
        }
    }
}

impl Gateway for Fake {
    async fn get(&self, path: &str) -> Result<Value, Error> {
        self.reads.set(self.reads.get() + 1);
        match path {
            "/repos/acme/internal" => Ok(
                json!({"id":55,"full_name":"acme/internal","private":self.private,"visibility":"private","has_issues":true,"archived":false}),
            ),
            "/repos/acme/internal/issues?state=all&sort=created&direction=desc&per_page=100&page=1" => {
                Ok(self.issues.clone())
            }
            "/repos/acme/internal/issues?state=all&sort=created&direction=desc&per_page=1" => {
                Ok(json!([self.issues[0]]))
            }
            "/repos/acme/internal/issues/42" => Ok(json!({"number":42})),
            _ => Err(Error::Unavailable),
        }
    }
    async fn create(&self, path: &str, body: Value) -> Result<Value, Error> {
        assert_eq!(path, "/repos/acme/internal/issues");
        self.created.borrow_mut().push(body);
        if self.lost_response {
            Err(Error::Unavailable)
        } else {
            Ok(json!({"number":42}))
        }
    }
    async fn infer(&self, model: Option<&ModelName>, data: Value) -> Result<Value, Error> {
        assert_eq!(
            data,
            json!({"ticket":"登录失败","candidates":[[8,"无法登录"]]})
        );
        self.models.borrow_mut().push(model.cloned());
        Ok(self.decision.clone())
    }
}

fn setup() -> Result<(Binding, Mutex<Organization>, String), Error> {
    setup_with_profile(OrganizationProfile::default())
}

fn setup_with_profile(
    profile: OrganizationProfile,
) -> Result<(Binding, Mutex<Organization>, String), Error> {
    let (mut org, session) =
        Organization::provision_with_profile(OrgId(1), &[QueueId(1)], profile)?;
    let mut admin = org.admin(session.expose())?;
    let project = admin.create_project(QueueId(1), "服务台", "acme/internal")?;
    let mut access = admin.access(QueueId(1))?;
    let bot = access.add_bot(Platform::Feishu, "tenant/app", "chat")?;
    for sender in ["alice", "ben", "chen"] {
        access.add_member(bot, sender)?;
    }
    admin.set_project_roles(project, MemberId(1), &[ProjectRole::Requester])?;
    admin.set_project_roles(project, MemberId(2), &[ProjectRole::Reviewer])?;
    admin.set_project_roles(project, MemberId(3), &[ProjectRole::Executor])?;
    for (sender, message, text) in [
        ("alice", "m", "建单 P1 登录失败"),
        ("ben", "review", "通过 #1"),
    ] {
        org.receive(Incoming {
            platform: Platform::Feishu,
            app: "tenant/app",
            chat: "chat",
            sender,
            message,
            text,
            mentioned: true,
        })?;
    }
    Ok((
        Binding {
            org: OrgId(1),
            project,
            repository: "acme/internal".to_owned(),
            repository_id: 55,
        },
        Mutex::new(org),
        session.expose().to_owned(),
    ))
}

#[tokio::test]
async fn issue_deduplication_uses_the_model_selected_at_claim() -> Result<(), Error> {
    let first = ModelName::try_from("test-model:small")?;
    let second = ModelName::try_from("test-model:large")?;
    let profile = OrganizationProfile::new(None, vec![first.clone(), second.clone()], None)?;
    let (binding, tenant, cookie) = setup_with_profile(profile)?;
    let job = {
        let mut org = tenant.lock().map_err(|_| Error::Unavailable)?;
        org.admin(&cookie)?.set_issue_model(Some(first.clone()))?;
        let job = org
            .claim_issue(binding.project, &binding.repository)?
            .ok_or(Error::NotFound)?;
        org.admin(&cookie)?.set_issue_model(Some(second))?;
        job
    };
    let fake = Fake::with(json!({"decision":"match","number":8}));
    assert_eq!(binding.sync(&tenant, &fake, &job).await?, 8);
    assert_eq!(fake.models.borrow().as_slice(), &[Some(first)]);
    Ok(())
}

#[tokio::test]
async fn disabling_deepseek_revokes_external_access_for_a_claimed_job() -> Result<(), Error> {
    let external = ModelName::try_from("deepseek/test-model")?;
    let profile = OrganizationProfile::new(None, vec![external.clone()], Some(external.clone()))?;
    let (binding, tenant, cookie) = setup_with_profile(profile)?;
    let job = {
        let mut org = tenant.lock().map_err(|_| Error::Unavailable)?;
        let job = org
            .claim_issue(binding.project, &binding.repository)?
            .ok_or(Error::NotFound)?;
        let mut admin = org.admin(&cookie)?;
        admin.set_issue_model(None)?;
        admin.set_issue_model(Some(external))?;
        job
    };
    let fake = Fake::with(json!({"decision":"match","number":8}));
    assert_eq!(
        binding.sync(&tenant, &fake, &job).await,
        Err(Error::Forbidden)
    );
    assert!(fake.models.borrow().is_empty());
    Ok(())
}

#[tokio::test]
async fn matched_closed_issue_is_reused_and_privately_sent_to_the_assignee() -> Result<(), Error> {
    let (binding, tenant, _) = setup()?;
    let fake = Fake::with(json!({"decision":"match","number":8}));
    assert_eq!(
        binding.run(&tenant, &fake).await?,
        Outcome::Linked(TicketId(1), 8)
    );
    assert!(fake.created.borrow().is_empty());
    assert_eq!(fake.models.borrow().as_slice(), &[None]);
    let org = tenant.lock().map_err(|_| Error::Unavailable)?;
    let install = Installation::new(
        OrgId(1),
        Connection::Feishu {
            tenant: "tenant",
            app_id: "app",
            bot_open_id: "bot",
        },
    );
    let dm = install.next_direct(&org, BotId(1)).ok_or(Error::NotFound)?;
    assert_eq!(dm.body["receive_id"], "chen");
    assert!(
        dm.body
            .to_string()
            .contains("https://github.com/acme/internal/issues/8")
    );
    let push = install.next_push(&org, BotId(1)).ok_or(Error::NotFound)?;
    assert_eq!(push.body["receive_id"], "chat");
    assert_eq!(push.body["content"], r#"{"text":"工单 #1 · 执行中"}"#);
    Ok(())
}

#[tokio::test]
async fn no_match_creates_once_only_after_rechecking_repository() -> Result<(), Error> {
    let (binding, tenant, _) = setup()?;
    let fake = Fake::with(json!({"decision":"none","number":0}));
    assert_eq!(
        binding.run(&tenant, &fake).await?,
        Outcome::Linked(TicketId(1), 42)
    );
    assert_eq!(binding.run(&tenant, &fake).await?, Outcome::Idle);
    assert_eq!(fake.reads.get(), 4);
    assert_eq!(
        fake.created.borrow().as_slice(),
        &[json!({"title":"登录失败","body":"工单编号 1。已通过项目审查。"})]
    );
    Ok(())
}

#[tokio::test]
async fn unverifiable_inputs_do_not_authorize_publication() -> Result<(), Error> {
    let none = json!({"decision":"none","number":0});
    let mut public = Fake::with(none.clone());
    public.private = false;
    let mut failed = Fake::with(none);
    failed.issues = Value::Null;
    for fake in [
        public,
        failed,
        Fake::with(json!({"decision":"unsure","number":0})),
        Fake::with(json!({"decision":"match","number":91})),
        Fake::with(json!({"decision":"match","number":9999})),
        Fake::with(json!({"decision":"none","number":0,"url":"other"})),
    ] {
        let (binding, tenant, _) = setup()?;
        assert_eq!(
            binding.run(&tenant, &fake).await?,
            Outcome::NeedsReview(TicketId(1))
        );
        assert!(fake.created.borrow().is_empty());
        assert!(
            tenant
                .lock()
                .map_err(|_| Error::Unavailable)?
                .next_notice(BotId(1))
                .is_none()
        );
    }
    Ok(())
}

#[tokio::test]
async fn lost_create_response_requires_manual_get_only_verification() -> Result<(), Error> {
    let (binding, tenant, cookie) = setup()?;
    let mut fake = Fake::with(json!({"decision":"none","number":0}));
    fake.lost_response = true;
    assert_eq!(
        binding.run(&tenant, &fake).await?,
        Outcome::NeedsReview(TicketId(1))
    );
    assert_eq!(binding.run(&tenant, &fake).await?, Outcome::Idle);
    tenant
        .lock()
        .map_err(|_| Error::Unavailable)?
        .admin(&cookie)?
        .verify_issue(TicketId(1), 42)?;
    assert_eq!(
        binding.run(&tenant, &fake).await?,
        Outcome::Linked(TicketId(1), 42)
    );
    assert_eq!(fake.created.borrow().len(), 1);
    Ok(())
}
