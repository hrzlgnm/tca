// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Account setup (ADR 0007, decision #13): one smart form, discovery in a fixed
//! order, credentials only in the keyring.

use std::{
    fmt,
    sync::{Arc, Mutex},
};

use keyring_core::{CredentialStore, Entry};
use reqwest::blocking::Client;
use url::Url;

use crate::{
    attendees::{is_email_address, same_address},
    contract::{ApiError, ErrorKind},
    dav::{self, DavError, Login},
    ical::bare_address,
    logging::{self, Category, Field, Level, Operation, Sanitized},
    mutex::lock,
    store::{AccountId, NewAccount, Store, StoreError, StoredAccount},
};

/// Where the URL an Account ended up with came from, in the order they are tried.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    WellKnown,
    Input,
    KnownProvider,
    Advanced,
}

impl Via {
    /// A closed name for records: which source the URL came from, never the URL.
    pub const fn name(self) -> &'static str {
        match self {
            Via::WellKnown => "well_known",
            Via::Input => "input",
            Via::KnownProvider => "known_provider",
            Via::Advanced => "advanced",
        }
    }
}

/// What the setup form holds, the password aside.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SetupForm {
    /// An email address, a host name or a URL.
    pub address: String,
    pub username: String,
    /// The "Advanced: server URL" field; when set, it is the only URL tried.
    pub advanced_url: Option<String>,
}

#[derive(Debug)]
pub enum SetupError {
    /// The address is neither an email address, a host name nor a URL.
    InvalidAddress(String),
    /// Plain http to anything but this machine.
    Insecure(String),
    /// A URL with a user name or password in it; the text is not kept, so
    /// the password can't leak through the message.
    CredentialsInUrl,
    /// No keyring (Secret Service) to keep the password in; nothing is saved.
    NoKeyring,
    /// Discovery found no CalDAV server; `tried` says what failed, one line
    /// per URL, so the Advanced field can open with it.
    NeedsServerUrl {
        tried: Vec<String>,
    },
    WrongLogin,
    /// The login worked, but the server offers no Calendar for Events there.
    NoCalendars(String),
    /// Neither the address nor the user name is an email address, so the
    /// Account would have no identity for Invitations to match.
    NoEmailAddress,
    /// An alias the user typed is no email address.
    InvalidEmailAddress(String),
    /// This login on this server is already an Account.
    AccountExists,
    UnknownAccount,
    Server(String),
    Keyring(String),
    Store(StoreError),
}

impl fmt::Display for SetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidAddress(text) => {
                write!(f, "{text:?} is no email address, server name or URL")
            }
            Self::Insecure(text) => write!(
                f,
                "{text} uses plain http; only https is allowed, except to this computer"
            ),
            Self::NoKeyring => f.write_str(
                "no keyring is available to keep the password in; start a Secret Service \
                 provider such as gnome-keyring and try again",
            ),
            Self::NeedsServerUrl { tried } => {
                write!(f, "no calendar server was found: {}", tried.join("; "))
            }
            Self::WrongLogin => f.write_str("the server refused this user name and password"),
            Self::InvalidEmailAddress(text) => write!(f, "{text:?} is not an email address"),
            Self::NoEmailAddress => f.write_str(
                "no email address given: enter one as the address or user name, so \
                 Invitations can be matched to the Account",
            ),
            Self::AccountExists => f.write_str("this login on this server is already added"),
            Self::UnknownAccount => f.write_str("the Account no longer exists"),
            Self::Server(what) => write!(f, "the server failed: {what}"),
            Self::CredentialsInUrl => f.write_str(
                "the URL contains a user name or password; enter them in their own fields",
            ),
            Self::NoCalendars(url) => write!(f, "{url} has no calendars for events"),
            Self::Keyring(what) => write!(f, "the keyring failed: {what}"),
            Self::Store(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for SetupError {}

/// The setup form's refusals in the contract's one vocabulary: the kind is
/// what a consumer branches on, the message keeps the specific.
impl From<SetupError> for ApiError {
    fn from(err: SetupError) -> Self {
        let message = err.to_string();
        let kind = match err {
            SetupError::InvalidAddress(_)
            | SetupError::Insecure(_)
            | SetupError::CredentialsInUrl
            | SetupError::NoCalendars(_)
            | SetupError::NoEmailAddress
            | SetupError::InvalidEmailAddress(_)
            | SetupError::AccountExists => ErrorKind::Validation,
            SetupError::NeedsServerUrl { tried } => {
                return ApiError::validation(message).with_tried(tried);
            }
            SetupError::WrongLogin => ErrorKind::NeedsLogin,
            SetupError::UnknownAccount => ErrorKind::NotFound,
            SetupError::Server(_) => ErrorKind::Network,
            SetupError::NoKeyring | SetupError::Keyring(_) | SetupError::Store(_) => {
                ErrorKind::Internal
            }
        };
        ApiError::new(kind, message)
    }
}

impl From<StoreError> for SetupError {
    fn from(err: StoreError) -> Self {
        Self::Store(err)
    }
}

impl From<DavError> for SetupError {
    fn from(err: DavError) -> Self {
        match err {
            DavError::Unauthorized => Self::WrongLogin,
            other => Self::Server(other.to_string()),
        }
    }
}

impl From<keyring_core::Error> for SetupError {
    fn from(err: keyring_core::Error) -> Self {
        match err {
            keyring_core::Error::NoDefaultStore | keyring_core::Error::NoStorageAccess(_) => {
                Self::NoKeyring
            }
            other => Self::Keyring(other.to_string()),
        }
    }
}

/// The URL discovery settled on, shown before the password is asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub url: String,
    pub via: Via,
}

/// An Account just added, with the names of its Calendars.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Added {
    pub id: AccountId,
    pub url: String,
    pub calendars: Vec<String>,
}

/// Adds, lists and removes Accounts, keeping their passwords in the keyring
/// and only there (decision #13).
pub struct AccountSetup {
    keyring: Option<Arc<CredentialStore>>,
    /// The effective app identifier, used as the keyring service passwords
    /// are filed under: development builds never store a password where
    /// the release app reads.
    app_id: String,
    client: Client,
}

impl AccountSetup {
    /// `keyring` is `None` when the platform has no credential store; every
    /// setup step then stops with [`SetupError::NoKeyring`].
    pub fn new(keyring: Option<Arc<CredentialStore>>, app_id: &str) -> Self {
        Self {
            keyring,
            app_id: app_id.to_owned(),
            client: crate::http::client(),
        }
    }

    /// Uses the platform keyring that `keyring` installed as the default
    /// store, if it could; [`SetupError::NoKeyring`] otherwise.
    pub fn with_default_keyring(app_id: &str) -> Self {
        Self::new(keyring_core::get_default_store(), app_id)
    }

    /// Phase one: resolves the server URL without a password.
    pub fn preview(&self, form: &SetupForm) -> Result<Preview, SetupError> {
        logging::outcome(
            Category::Account,
            Operation::ACCOUNT_PREVIEW,
            Level::Debug,
            || self.preview_inner(form),
            |preview| vec![Field::Kind(preview.via.name())],
        )
    }

    fn preview_inner(&self, form: &SetupForm) -> Result<Preview, SetupError> {
        self.keyring()?;
        // The UI previews before it adds: a form that can never become an
        // Account is refused before its server is probed.
        email_address(form)?;
        let (url, via) = self.resolve(form)?;
        Ok(Preview {
            url: url.into(),
            via,
        })
    }

    /// Phase two: logs in at `url`, the URL [`AccountSetup::preview`] showed
    /// (never discovered again, so the password goes nowhere the user didn't
    /// see), saves the Account with every Calendar that takes Events and keeps
    /// the password in the keyring. Nothing is saved when any step fails. The
    /// store is locked only to read and write it, never while waiting on the
    /// server.
    pub fn add(
        &self,
        store: &Mutex<Store>,
        form: &SetupForm,
        url: &str,
        password: &str,
    ) -> Result<Added, SetupError> {
        logging::outcome(
            Category::Account,
            Operation::ACCOUNT_ADD,
            Level::Info,
            || self.add_inner(store, form, url, password),
            |added| {
                vec![
                    Field::Id("account", added.id.raw()),
                    Field::Count("calendars", added.calendars.len() as u64),
                ]
            },
        )
    }

    fn add_inner(
        &self,
        store: &Mutex<Store>,
        form: &SetupForm,
        url: &str,
        password: &str,
    ) -> Result<Added, SetupError> {
        let keyring = self.keyring()?;
        let url = checked_url(url)?;
        let username = form.username.trim();
        // Before any network use: an Account without an email address could
        // never match an Invitation, so it is not worth logging in for.
        let email_address = email_address(form)?;
        if lock(store).find_account(url.as_str(), username)?.is_some() {
            return Err(SetupError::AccountExists);
        }
        let found = dav::calendars(&self.client, &url, &Login { username, password })?;
        if found.calendars.is_empty() {
            // A plain WebDAV server passes discovery; an Account with
            // nothing to show is no use, and v1 can't create Calendars.
            return Err(SetupError::NoCalendars(url.to_string()));
        }
        let mut store = lock(store);
        // Checked again: another add may have finished while this one waited.
        if store.find_account(url.as_str(), username)?.is_some() {
            return Err(SetupError::AccountExists);
        }
        let account = NewAccount {
            base_url: url.to_string(),
            username: username.to_owned(),
            email_address,
        };
        let entry = entry(keyring, &self.app_id, &account)?;
        let pairs: Vec<_> = found
            .calendars
            .iter()
            .map(|cal| (cal.href.as_str(), cal.display_name.as_str(), cal.read_only))
            .collect();
        // The row first, then the password: undoing a row is reliable, undoing
        // a keyring write is not. Interrupted in between, the Account shows
        // Needs login instead of leaving a password nobody owns.
        let id = store.add_account_with_calendars(&account, &pairs)?;
        if let Err(err) = store
            .set_account_user_addresses(id, found.user_addresses.as_deref().unwrap_or_default())
            .and_then(|()| store.set_account_outbox_url(id, found.outbox_url.as_deref()))
            .and_then(|()| store.set_account_scheduling(id, found.scheduling_available))
        {
            // No password is stored yet: leave no half-added Account.
            store.remove_account(id)?;
            return Err(err.into());
        }
        if let Err(err) = entry.set_password(password) {
            store.remove_account(id)?;
            return Err(err.into());
        }
        Ok(Added {
            id,
            url: account.base_url,
            calendars: found
                .calendars
                .into_iter()
                .map(|cal| cal.display_name)
                .collect(),
        })
    }

    /// Every Account. One whose password the keyring can't give (missing,
    /// locked, or no keyring at all) needs login; the list itself never fails
    /// on the keyring, so Accounts can still be seen and removed.
    /// The store is locked only to copy the rows: a keyring that is slow to
    /// answer (an unlock prompt) must not hold up other store users.
    pub fn accounts(&self, store: &Mutex<Store>) -> Result<Vec<StoredAccount>, SetupError> {
        let mut accounts = lock(store).accounts()?;
        for stored in &mut accounts {
            if !stored.needs_login && !matches!(self.password(&stored.account), Ok(Some(_))) {
                stored.needs_login = true;
            }
        }
        Ok(accounts)
    }

    /// The Account's password, if the keyring still has it.
    pub fn password(&self, account: &NewAccount) -> Result<Option<String>, SetupError> {
        match entry(self.keyring()?, &self.app_id, account)?.get_password() {
            Ok(password) => Ok(Some(password)),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    /// Checks a new password for an Account that needs login and, once the
    /// server takes it, stores it and clears the state.
    pub fn log_in_again(
        &self,
        store: &Mutex<Store>,
        id: AccountId,
        password: &str,
    ) -> Result<(), SetupError> {
        logging::outcome(
            Category::Account,
            Operation::ACCOUNT_LOGIN,
            Level::Info,
            || self.log_in_again_inner(store, id, password),
            |()| {
                vec![
                    Field::Id("account", id.raw()),
                    Field::Flag("needs_login", false),
                ]
            },
        )
    }

    fn log_in_again_inner(
        &self,
        store: &Mutex<Store>,
        id: AccountId,
        password: &str,
    ) -> Result<(), SetupError> {
        let keyring = self.keyring()?;
        let account = lock(store).account(id)?.ok_or(SetupError::UnknownAccount)?;
        let url = checked_url(&account.base_url)?;
        let login = Login {
            username: &account.username,
            password,
        };
        let found = dav::calendars(&self.client, &url, &login)?;
        // Held while the password is written: `remove` takes the same lock,
        // so an Account removed meanwhile gets no orphaned password.
        // The same Account, not just the same id: SQLite may hand a removed
        // Account's id to a new one.
        let store = lock(store);
        if store.account(id)?.as_ref() != Some(&account) {
            return Err(SetupError::UnknownAccount);
        }
        entry(keyring, &self.app_id, &account)?.set_password(password)?;
        if let Some(addresses) = &found.user_addresses {
            store.set_account_user_addresses(id, addresses)?;
        }
        store.set_account_outbox_url(id, found.outbox_url.as_deref())?;
        store.set_account_scheduling(id, found.scheduling_available)?;
        store.set_needs_login(id, false)?;
        Ok(())
    }

    /// Removes an Account, its Calendars, unsynced changes and password. The
    /// UI warns first when [`StoredAccount::unsynced_changes`] is not zero.
    /// The password goes first, so a keyring failure, or no keyring at all,
    /// leaves the Account whole to retry.
    pub fn remove(&self, store: &mut Store, id: AccountId) -> Result<(), SetupError> {
        logging::outcome(
            Category::Account,
            Operation::ACCOUNT_REMOVE,
            Level::Info,
            || self.remove_inner(store, id),
            |()| vec![Field::Id("account", id.raw())],
        )
    }

    fn remove_inner(&self, store: &mut Store, id: AccountId) -> Result<(), SetupError> {
        let account = store.account(id)?.ok_or(SetupError::UnknownAccount)?;
        // Without a keyring the password can't be deleted; the Account stays
        // so it can still be removed later, password and all.
        match entry(self.keyring()?, &self.app_id, &account)?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => {}
            Err(err) => return Err(err.into()),
        }
        store.remove_account(id)?;
        Ok(())
    }

    fn keyring(&self) -> Result<&Arc<CredentialStore>, SetupError> {
        self.keyring.as_ref().ok_or(SetupError::NoKeyring)
    }

    /// Tries the candidates in order; the first that answers like a WebDAV
    /// server wins. Nothing is guessed: if none does, say what each did.
    fn resolve(&self, form: &SetupForm) -> Result<(Url, Via), SetupError> {
        let mut tried = Vec::new();
        for (url, via) in candidates(form)? {
            match dav::probe(&self.client, &url) {
                Ok(found) => return Ok((found, via)),
                Err(err) => tried.push(format!("{url}: {err}")),
            }
        }
        Err(SetupError::NeedsServerUrl { tried })
    }
}

/// One keyring entry per Account, keyed by its login and server.
fn entry(
    keyring: &Arc<CredentialStore>,
    app_id: &str,
    account: &NewAccount,
) -> Result<Entry, SetupError> {
    let user = format!("{}@{}", account.username, account.base_url);
    Ok(keyring.build(app_id, &user, None)?)
}

/// The Account's email address: the typed address when it is one, else the
/// user name when that is one. It names the Account and is the fallback
/// identity for Invitations, so there is no Account without it.
fn email_address(form: &SetupForm) -> Result<String, SetupError> {
    let address = form.address.trim();
    if is_email_address(address) {
        return Ok(address.to_owned());
    }
    let username = form.username.trim();
    if is_email_address(username) {
        return Ok(username.to_owned());
    }
    Err(SetupError::NoEmailAddress)
}

/// The URLs to try, in discovery order: `.well-known/caldav` on the host, the
/// input as a URL, then the known-provider table. The Advanced URL replaces them all.
fn candidates(form: &SetupForm) -> Result<Vec<(Url, Via)>, SetupError> {
    if let Some(advanced) = form.advanced_url.as_deref().map(str::trim)
        && !advanced.is_empty()
    {
        return Ok(vec![(checked_url(advanced)?, Via::Advanced)]);
    }
    let address = form.address.trim();
    let input = match address.split_once('@') {
        Some((local, domain)) if !address.contains('/') && !local.is_empty() => {
            checked_url(&format!("https://{domain}/"))?
        }
        _ if address.contains("://") => checked_url(address)?,
        _ => checked_url(&format!("https://{address}"))?,
    };
    let mut well_known = input.clone();
    well_known.set_path("/.well-known/caldav");
    well_known.set_query(None);
    let mut found = vec![(well_known, Via::WellKnown), (input.clone(), Via::Input)];
    let host = input.host_str().unwrap_or_default();
    found.extend(
        KNOWN_PROVIDERS
            .iter()
            .filter(|(domain, _)| *domain == host)
            .filter_map(|(_, url)| Url::parse(url).ok())
            .map(|url| (url, Via::KnownProvider)),
    );
    Ok(found)
}

/// Providers that can't be discovered, by host: `(host, CalDAV URL)`. Empty in v1.
const KNOWN_PROVIDERS: &[(&str, &str)] = &[];

/// The addresses an Account's user is known by, the first being primary: the
/// principal's calendar-user-address-set in its order when discovery stored
/// it, else the Account's email address; then the aliases the user added by
/// hand, unless already listed. Empty when none is known.
pub(crate) fn account_addresses(account: &StoredAccount) -> Vec<String> {
    effective_addresses(
        &account.account.email_address,
        &account.user_addresses,
        &account.alias_addresses,
    )
}

/// [`account_addresses`] from the three stored values it is made of.
pub(crate) fn effective_addresses(
    email: &str,
    user_addresses: &[String],
    alias_addresses: &[String],
) -> Vec<String> {
    let mut found = if !user_addresses.is_empty() {
        user_addresses.to_vec()
    } else if email.trim().is_empty() {
        vec![]
    } else {
        vec![email.to_owned()]
    };
    for alias in alias_addresses {
        add_address(&mut found, alias);
    }
    found
}

/// Appends `address` unless it is blank or `list` has it already, ignoring
/// case and `mailto:`.
fn add_address(list: &mut Vec<String>, address: &str) {
    if !bare_address(address.trim()).is_empty()
        && !list.iter().any(|one| same_address(one, address))
    {
        list.push(address.to_owned());
    }
}

/// Replaces the alias email addresses the user added to an Account by hand.
/// Blank entries are skipped and each address is kept once, without its
/// `mailto:`; one that is no email address refuses the whole list.
pub fn set_alias_addresses(
    store: &Store,
    id: AccountId,
    aliases: &[String],
) -> Result<(), SetupError> {
    if store.account(id)?.is_none() {
        return Err(SetupError::UnknownAccount);
    }
    let mut kept = vec![];
    for alias in aliases {
        let address = bare_address(alias.trim()).trim();
        if address.is_empty() {
            continue;
        }
        if !is_email_address(address) {
            return Err(SetupError::InvalidEmailAddress(address.to_owned()));
        }
        add_address(&mut kept, address);
    }
    store.set_account_alias_addresses(id, &kept)?;
    Ok(())
}

/// Parses a URL and applies the TLS rule: https, or http to this machine only.
pub(crate) fn checked_url(text: &str) -> Result<Url, SetupError> {
    // Checked before parsing, so not even a parse error can echo a password.
    if let Some((_, rest)) = text.split_once("://")
        && rest
            .split(['/', '?', '#'])
            .next()
            .is_some_and(|authority| authority.contains('@'))
    {
        return Err(SetupError::CredentialsInUrl);
    }
    let mut url = Url::parse(text).map_err(|_| SetupError::InvalidAddress(text.to_owned()))?;
    // Never sent to the server, so it must not make one server two Accounts.
    url.set_fragment(None);
    if !url.username().is_empty() || url.password().is_some() {
        return Err(SetupError::CredentialsInUrl);
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(SetupError::InvalidAddress(text.to_owned()));
    }
    match url.scheme() {
        "https" => Ok(url),
        "http" if is_local(&url) => Ok(url),
        "http" => Err(SetupError::Insecure(text.to_owned())),
        _ => Err(SetupError::InvalidAddress(text.to_owned())),
    }
}

fn is_local(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

impl Sanitized for SetupError {
    fn kind(&self) -> &'static str {
        match self {
            Self::InvalidAddress(_) => "invalid_address",
            Self::Insecure(_) => "insecure",
            Self::CredentialsInUrl => "credentials_in_url",
            Self::NoKeyring => "no_keyring",
            Self::NeedsServerUrl { .. } => "needs_server_url",
            Self::WrongLogin => "wrong_login",
            Self::NoCalendars(_) => "no_calendars",
            Self::NoEmailAddress => "no_email_address",
            Self::InvalidEmailAddress(_) => "invalid_email_address",
            Self::AccountExists => "account_exists",
            Self::UnknownAccount => "unknown_account",
            Self::Server(_) => "server",
            Self::Keyring(_) => "keyring",
            Self::Store(_) => "store",
        }
    }

    fn status(&self) -> Option<u16> {
        matches!(self, Self::WrongLogin).then_some(401)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(address: &str) -> SetupForm {
        SetupForm {
            address: address.into(),
            ..SetupForm::default()
        }
    }

    fn urls(form: &SetupForm) -> Vec<(String, Via)> {
        candidates(form)
            .unwrap()
            .into_iter()
            .map(|(url, via)| (url.to_string(), via))
            .collect()
    }

    #[test]
    fn an_email_address_tries_its_domain_well_known_first() {
        assert_eq!(
            urls(&form("ada@example.org")),
            [
                (
                    "https://example.org/.well-known/caldav".into(),
                    Via::WellKnown
                ),
                ("https://example.org/".into(), Via::Input),
            ]
        );
    }

    #[test]
    fn a_bare_host_or_url_is_tried_as_given_after_its_well_known() {
        assert_eq!(
            urls(&form("dav.example.org/remote.php/dav")),
            [
                (
                    "https://dav.example.org/.well-known/caldav".into(),
                    Via::WellKnown
                ),
                ("https://dav.example.org/remote.php/dav".into(), Via::Input),
            ]
        );
    }

    #[test]
    fn the_advanced_url_is_the_only_one_tried() {
        let form = SetupForm {
            address: "ada@example.org".into(),
            advanced_url: Some("https://posteo.de:8443/".into()),
            ..SetupForm::default()
        };
        assert_eq!(
            urls(&form),
            [("https://posteo.de:8443/".into(), Via::Advanced)]
        );
    }

    #[test]
    fn plain_http_is_refused_except_to_this_machine() {
        assert!(matches!(
            candidates(&form("http://dav.example.org/")),
            Err(SetupError::Insecure(_))
        ));
        for local in [
            "http://localhost:5232/",
            "http://127.0.0.1:5233/",
            "http://[::1]/",
        ] {
            assert!(candidates(&form(local)).is_ok(), "{local}");
        }
    }

    #[test]
    fn a_url_with_a_login_in_it_is_refused_without_repeating_it() {
        for url in [
            "https://me:secret@dav.example.org/",
            "https://me@dav.example.org/",
        ] {
            let err = checked_url(url).unwrap_err();
            assert!(matches!(err, SetupError::CredentialsInUrl), "{url}");
            assert!(!err.to_string().contains("secret"));
        }
    }

    #[test]
    fn an_unparsable_url_with_a_password_never_shows_it() {
        for url in ["https://me:secret@/", "https://me:secret@:99999/dav"] {
            let err = checked_url(url).unwrap_err();
            assert!(
                matches!(err, SetupError::CredentialsInUrl),
                "{url}: {err:?}"
            );
        }
        // An @ in the path is no login.
        assert!(checked_url("https://dav.example.org/users/ada@example.org/").is_ok());
    }

    #[test]
    fn a_fragment_is_dropped_so_one_server_is_one_url() {
        let a = checked_url("https://dav.example.org/dav/#a").unwrap();
        let b = checked_url("https://dav.example.org/dav/#b").unwrap();
        assert_eq!(a.as_str(), "https://dav.example.org/dav/");
        assert_eq!(a, b);
    }

    #[test]
    fn something_that_is_no_address_is_refused() {
        for bad in ["", "ftp://example.org/", "https://"] {
            assert!(
                matches!(candidates(&form(bad)), Err(SetupError::InvalidAddress(_))),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn setup_refusals_collapse_into_the_contract_kinds() {
        let kind = |err| ApiError::from(err).kind;
        assert_eq!(
            kind(SetupError::InvalidAddress("x".into())),
            ErrorKind::Validation
        );
        assert_eq!(kind(SetupError::WrongLogin), ErrorKind::NeedsLogin);
        assert_eq!(kind(SetupError::UnknownAccount), ErrorKind::NotFound);
        assert_eq!(kind(SetupError::Server("down".into())), ErrorKind::Network);
        assert_eq!(kind(SetupError::NoKeyring), ErrorKind::Internal);
        // Discovery's attempts ride along: their presence opens Advanced.
        let found_none = ApiError::from(SetupError::NeedsServerUrl {
            tried: vec!["https://dav.example.org/: 404".into()],
        });
        assert_eq!(found_none.kind, ErrorKind::Validation);
        assert_eq!(
            found_none.tried,
            Some(vec!["https://dav.example.org/: 404".into()])
        );
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::*;

    #[test]
    fn setup_errors_describe_and_convert_from_every_source() {
        assert!(
            SetupError::Keyring("locked".into())
                .to_string()
                .contains("locked")
        );
        let store = SetupError::from(StoreError::NotALocalRow("row".into()));
        assert!(store.to_string().contains("row"));
        assert_eq!(
            ApiError::from(SetupError::Keyring("x".into())).kind,
            ErrorKind::Internal
        );
        assert_eq!(
            ApiError::from(SetupError::from(StoreError::NotALocalRow("x".into()))).kind,
            ErrorKind::Internal
        );

        let unauthorized = SetupError::from(DavError::Unauthorized);
        assert!(matches!(unauthorized, SetupError::WrongLogin));
        let server = SetupError::from(DavError::Unexpected("boom".into()));
        assert!(matches!(&server, SetupError::Server(message) if message == "boom"));
        assert_eq!(ApiError::from(server).kind, ErrorKind::Network);

        assert!(matches!(
            SetupError::from(keyring_core::Error::NoStorageAccess("locked".into())),
            SetupError::NoKeyring
        ));
        let other_keyring = SetupError::from(keyring_core::Error::NoEntry);
        assert!(matches!(other_keyring, SetupError::Keyring(_)));
        assert_eq!(Sanitized::kind(&other_keyring), "keyring");
        assert_eq!(Sanitized::kind(&store), "store");
        assert_eq!(Sanitized::status(&SetupError::WrongLogin), Some(401));
        assert_eq!(Sanitized::status(&SetupError::NoKeyring), None);

        let _ = AccountSetup::with_default_keyring("com.example.test");
    }

    #[test]
    fn checked_url_handles_parser_credentials_and_unsupported_hosts() {
        let sneaky = checked_url("https:/user:secret@example.org/").unwrap_err();
        assert!(matches!(sneaky, SetupError::CredentialsInUrl), "{sneaky:?}");
        let no_host = checked_url("mailto:user@example.org").unwrap_err();
        assert!(
            matches!(no_host, SetupError::InvalidAddress(_)),
            "{no_host:?}"
        );
        assert!(!is_local(&Url::parse("mailto:user@example.org").unwrap()));
    }

    #[test]
    fn every_setup_error_has_a_kind() {
        let errors = [
            SetupError::InvalidAddress("url".into()),
            SetupError::Insecure("http://example.org".into()),
            SetupError::CredentialsInUrl,
            SetupError::NoKeyring,
            SetupError::NeedsServerUrl {
                tried: vec!["https://example.org".into()],
            },
            SetupError::WrongLogin,
            SetupError::NoCalendars("https://example.org".into()),
            SetupError::NoEmailAddress,
            SetupError::InvalidEmailAddress("bad".into()),
            SetupError::AccountExists,
            SetupError::UnknownAccount,
            SetupError::Server("down".into()),
            SetupError::Keyring("locked".into()),
            SetupError::Store(StoreError::NotALocalRow("row".into())),
        ];
        for error in &errors {
            assert!(!error.to_string().is_empty());
            assert!(!Sanitized::kind(error).is_empty());
        }
    }
}
