//! Transport-neutral run-profile admission. Built-in Normal/ReadOnly and
//! untrusted external profile values resolve through the same monotonic
//! intersection of host and caller ceilings.

use std::collections::BTreeSet;

pub const MAX_PROFILE_ID_BYTES: usize = 128;
pub const MAX_PROFILE_MODELS: usize = 128;
pub const MAX_PROFILE_TOOLS: usize = 128;

/// Host or caller/parent ceiling. Fields may only narrow another ceiling.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProfileLimits {
    pub read_only: bool,
    pub delegate: bool,
    pub allowed_models: BTreeSet<String>,
    pub allowed_tools: BTreeSet<String>,
}

/// Built-in role defaults. `Normal` maps to the existing `build` mode and
/// `ReadOnly` to the existing `plan` mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BuiltInProfile {
    Normal,
    ReadOnly,
}

impl BuiltInProfile {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "build",
            Self::ReadOnly => "plan",
        }
    }
}

/// Untrusted external profile value. `tools` is a complete allowlist; an
/// empty list disables all tools. `model: None` retains the admitted model.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExternalProfile {
    pub id: String,
    pub read_only: bool,
    pub delegate: bool,
    pub tools: Vec<String>,
    pub model: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProfileSelection {
    BuiltIn(BuiltInProfile),
    External(ExternalProfile),
}

impl From<BuiltInProfile> for ProfileSelection {
    fn from(profile: BuiltInProfile) -> Self {
        Self::BuiltIn(profile)
    }
}

impl From<ExternalProfile> for ProfileSelection {
    fn from(profile: ExternalProfile) -> Self {
        Self::External(profile)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProfileIdentity {
    Normal,
    ReadOnly,
    External(String),
}

impl ProfileIdentity {
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Normal => "build",
            Self::ReadOnly => "plan",
            Self::External(id) => id,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileError {
    InvalidLimits,
    InvalidProfile,
    Limit,
    ModelNotAllowed,
    ToolNotAllowed,
}

/// Owned admission result. Queue this value with the accepted run; it has no
/// mutators, so a later profile selection or queued mode change cannot alter
/// its constraints, tools or model binding.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedProfile {
    identity: ProfileIdentity,
    read_only: bool,
    delegate: bool,
    model: String,
    tools: BTreeSet<String>,
}

impl ResolvedProfile {
    #[must_use]
    pub fn identity(&self) -> &ProfileIdentity {
        &self.identity
    }

    #[must_use]
    pub fn read_only(&self) -> bool {
        self.read_only
    }

    #[must_use]
    pub fn delegate(&self) -> bool {
        self.delegate
    }

    #[must_use]
    pub fn model(&self) -> &str {
        &self.model
    }

    #[must_use]
    pub fn tools(&self) -> &BTreeSet<String> {
        &self.tools
    }

    /// Ceiling a child inherits from this accepted run. The child keeps the
    /// parent's read-only and delegation restrictions and cannot widen the
    /// resolved tool allowlist or select a different model.
    #[must_use]
    pub fn child_limits(&self) -> ProfileLimits {
        ProfileLimits {
            read_only: self.read_only,
            delegate: self.delegate,
            allowed_models: BTreeSet::from([self.model.clone()]),
            allowed_tools: self.tools.clone(),
        }
    }
}

/// Resolve one selection for admission. Built-in and external profiles apply
/// the same `read_only` OR, `delegate` AND, model allowlist and tool
/// intersection. External values are untrusted and cannot widen any ceiling.
pub fn resolve_profile(
    selection: ProfileSelection,
    host: &ProfileLimits,
    caller: &ProfileLimits,
    admitted_model: &str,
) -> Result<ResolvedProfile, ProfileError> {
    validate_limits(host)?;
    validate_limits(caller)?;

    let (identity, profile_read_only, profile_delegate, requested_tools, requested_model) =
        match selection {
            ProfileSelection::BuiltIn(profile) => match profile {
                BuiltInProfile::Normal => (ProfileIdentity::Normal, false, true, None, None),
                BuiltInProfile::ReadOnly => (ProfileIdentity::ReadOnly, true, true, None, None),
            },
            ProfileSelection::External(profile) => {
                let tools = validate_external(&profile)?;
                let identity = ProfileIdentity::External(profile.id);
                (
                    identity,
                    profile.read_only,
                    profile.delegate,
                    Some(tools),
                    profile.model,
                )
            }
        };

    let read_only = host.read_only || caller.read_only || profile_read_only;
    let delegate = host.delegate && caller.delegate && profile_delegate;
    let model = requested_model.unwrap_or_else(|| admitted_model.to_owned());
    if !valid_id(&model)
        || !host.allowed_models.contains(&model)
        || !caller.allowed_models.contains(&model)
    {
        return Err(ProfileError::ModelNotAllowed);
    }
    let tools = match requested_tools {
        Some(requested) => {
            if requested
                .iter()
                .any(|tool| !host.allowed_tools.contains(tool))
            {
                return Err(ProfileError::ToolNotAllowed);
            }
            requested
                .intersection(&caller.allowed_tools)
                .cloned()
                .collect()
        }
        None => host
            .allowed_tools
            .intersection(&caller.allowed_tools)
            .cloned()
            .collect(),
    };
    Ok(ResolvedProfile {
        identity,
        read_only,
        delegate,
        model,
        tools,
    })
}

fn validate_limits(limits: &ProfileLimits) -> Result<(), ProfileError> {
    if limits.allowed_models.len() > MAX_PROFILE_MODELS
        || limits.allowed_tools.len() > MAX_PROFILE_TOOLS
    {
        return Err(ProfileError::Limit);
    }
    if limits.allowed_models.iter().any(|model| !valid_id(model))
        || limits.allowed_tools.iter().any(|tool| !valid_id(tool))
    {
        return Err(ProfileError::InvalidLimits);
    }
    Ok(())
}

fn validate_external(profile: &ExternalProfile) -> Result<BTreeSet<String>, ProfileError> {
    if profile.tools.len() > MAX_PROFILE_TOOLS {
        return Err(ProfileError::Limit);
    }
    if !valid_id(&profile.id)
        || matches!(profile.id.as_str(), "build" | "plan")
        || profile
            .model
            .as_deref()
            .is_some_and(|model| !valid_id(model))
    {
        return Err(ProfileError::InvalidProfile);
    }
    let mut tools = BTreeSet::new();
    for tool in &profile.tools {
        if !valid_id(tool) || !tools.insert(tool.clone()) {
            return Err(ProfileError::InvalidProfile);
        }
    }
    Ok(tools)
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_PROFILE_ID_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b':'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(read_only: bool, delegate: bool, models: &[&str], tools: &[&str]) -> ProfileLimits {
        ProfileLimits {
            read_only,
            delegate,
            allowed_models: models.iter().map(|value| (*value).to_owned()).collect(),
            allowed_tools: tools.iter().map(|value| (*value).to_owned()).collect(),
        }
    }

    fn external(
        id: &str,
        read_only: bool,
        delegate: bool,
        tools: &[&str],
        model: Option<&str>,
    ) -> ProfileSelection {
        ProfileSelection::External(ExternalProfile {
            id: id.to_owned(),
            read_only,
            delegate,
            tools: tools.iter().map(|value| (*value).to_owned()).collect(),
            model: model.map(str::to_owned),
        })
    }

    #[test]
    fn built_in_normal_and_read_only_share_host_caller_intersection() {
        let host = limits(false, true, &["m1", "m2"], &["read", "write", "delegate"]);
        let caller = limits(false, true, &["m1", "m2"], &["read", "write"]);

        let normal = resolve_profile(BuiltInProfile::Normal.into(), &host, &caller, "m1").unwrap();
        assert_eq!(normal.identity(), &ProfileIdentity::Normal);
        assert_eq!(normal.identity().as_str(), "build");
        assert!(!normal.read_only());
        assert!(normal.delegate());
        assert_eq!(normal.model(), "m1");
        assert_eq!(
            normal
                .tools()
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["read", "write"]
        );

        let plan = resolve_profile(BuiltInProfile::ReadOnly.into(), &host, &caller, "m2").unwrap();
        assert_eq!(plan.identity(), &ProfileIdentity::ReadOnly);
        assert_eq!(plan.identity().as_str(), "plan");
        assert!(plan.read_only());
        assert!(plan.delegate());
        assert_eq!(plan.model(), "m2");

        let host_read_only = limits(true, true, &["m1"], &["read"]);
        let still_read_only = resolve_profile(
            BuiltInProfile::Normal.into(),
            &host_read_only,
            &caller,
            "m1",
        )
        .unwrap();
        assert!(still_read_only.read_only());

        let caller_no_delegate = limits(false, false, &["m1"], &["read"]);
        let no_delegate = resolve_profile(
            BuiltInProfile::Normal.into(),
            &host,
            &caller_no_delegate,
            "m1",
        )
        .unwrap();
        assert!(!no_delegate.delegate());

        assert_eq!(
            resolve_profile(
                BuiltInProfile::Normal.into(),
                &host,
                &limits(false, true, &["m1"], &["read"]),
                "m2",
            )
            .unwrap_err(),
            ProfileError::ModelNotAllowed
        );
    }

    #[test]
    fn external_profile_can_only_narrow_trusted_ceilings() {
        let host = limits(true, false, &["m1"], &["read", "write"]);
        let caller = limits(false, true, &["m1"], &["read"]);
        let resolved = resolve_profile(
            external("review", false, true, &["read", "write"], None),
            &host,
            &caller,
            "m1",
        )
        .unwrap();
        assert_eq!(
            resolved.identity(),
            &ProfileIdentity::External("review".into())
        );
        assert!(resolved.read_only(), "external false cannot clear host");
        assert!(
            !resolved.delegate(),
            "external true cannot enable host denial"
        );
        assert_eq!(resolved.model(), "m1");
        assert_eq!(
            resolved
                .tools()
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["read"],
            "only caller and host intersection survives"
        );

        let normal_host = limits(false, true, &["m1", "m2"], &["read", "write"]);
        let normal_caller = limits(false, true, &["m1", "m2"], &["read", "write"]);
        let narrowed = resolve_profile(
            external("review", true, false, &["read"], Some("m2")),
            &normal_host,
            &normal_caller,
            "m1",
        )
        .unwrap();
        assert!(narrowed.read_only());
        assert!(!narrowed.delegate());
        assert_eq!(narrowed.model(), "m2");
        assert_eq!(
            narrowed
                .tools()
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["read"]
        );

        let empty = resolve_profile(
            external("no-tools", false, true, &[], None),
            &normal_host,
            &normal_caller,
            "m1",
        )
        .unwrap();
        assert!(empty.tools().is_empty());

        assert_eq!(
            resolve_profile(
                external("unknown", false, true, &["admin"], None),
                &normal_host,
                &normal_caller,
                "m1",
            )
            .unwrap_err(),
            ProfileError::ToolNotAllowed
        );
        assert_eq!(
            resolve_profile(
                external("wrong-model", false, true, &["read"], Some("m3")),
                &normal_host,
                &normal_caller,
                "m1",
            )
            .unwrap_err(),
            ProfileError::ModelNotAllowed
        );
        assert_eq!(
            resolve_profile(
                external("plan", false, true, &["read"], None),
                &normal_host,
                &normal_caller,
                "m1",
            )
            .unwrap_err(),
            ProfileError::InvalidProfile
        );
        assert_eq!(
            resolve_profile(
                external("dupe-tool", false, true, &["read", "read"], None),
                &normal_host,
                &normal_caller,
                "m1",
            )
            .unwrap_err(),
            ProfileError::InvalidProfile
        );
        assert_eq!(
            resolve_profile(
                BuiltInProfile::Normal.into(),
                &limits(false, true, &["bad id"], &["read"]),
                &normal_caller,
                "m1",
            )
            .unwrap_err(),
            ProfileError::InvalidLimits
        );
    }

    #[test]
    fn read_only_parent_keeps_child_read_only_and_narrow() {
        let host = limits(false, true, &["m1", "m2"], &["read", "write", "delegate"]);
        let caller = limits(false, true, &["m1", "m2"], &["read"]);
        let parent =
            resolve_profile(BuiltInProfile::ReadOnly.into(), &host, &caller, "m1").unwrap();
        let child_limits = parent.child_limits();
        assert!(child_limits.read_only);
        assert_eq!(
            child_limits
                .allowed_models
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["m1"]
        );
        assert_eq!(
            child_limits
                .allowed_tools
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["read"]
        );

        let child = resolve_profile(
            external("researcher", false, true, &["read", "write"], None),
            &host,
            &child_limits,
            "m1",
        )
        .unwrap();
        assert!(child.read_only(), "read-only parent forces read-only child");
        assert_eq!(child.model(), "m1");
        assert_eq!(
            child.tools().iter().map(String::as_str).collect::<Vec<_>>(),
            ["read"],
            "child cannot recover a tool the parent lacked"
        );

        assert_eq!(
            resolve_profile(
                external("researcher", false, true, &["read"], Some("m2")),
                &host,
                &child_limits,
                "m1",
            )
            .unwrap_err(),
            ProfileError::ModelNotAllowed
        );

        let caller_no_delegate = limits(false, false, &["m1", "m2"], &["read"]);
        let restricted_parent = resolve_profile(
            BuiltInProfile::Normal.into(),
            &host,
            &caller_no_delegate,
            "m1",
        )
        .unwrap();
        let child = resolve_profile(
            external("researcher", false, true, &["read"], None),
            &host,
            &restricted_parent.child_limits(),
            "m1",
        )
        .unwrap();
        assert!(!child.delegate(), "child cannot recover delegation");
    }

    #[test]
    fn queued_snapshot_is_owned_and_unchanged_by_later_selection() {
        let host = limits(false, true, &["m1", "m2"], &["read", "write"]);
        let caller = limits(false, true, &["m1", "m2"], &["read", "write"]);
        let queued = resolve_profile(
            external("review", false, false, &["read"], Some("m1")),
            &host,
            &caller,
            "m1",
        )
        .unwrap();
        let queued_snapshot = queued.clone();

        let next = resolve_profile(BuiltInProfile::Normal.into(), &host, &caller, "m2").unwrap();
        assert_eq!(queued, queued_snapshot);
        assert_eq!(
            queued.identity(),
            &ProfileIdentity::External("review".into())
        );
        assert!(!queued.read_only());
        assert!(!queued.delegate());
        assert_eq!(queued.model(), "m1");
        assert_eq!(
            queued
                .tools()
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["read"]
        );
        assert_eq!(next.identity(), &ProfileIdentity::Normal);
        assert_eq!(next.model(), "m2");
        assert!(next.delegate());
        assert_eq!(
            next.tools().iter().map(String::as_str).collect::<Vec<_>>(),
            ["read", "write"]
        );
    }
}
