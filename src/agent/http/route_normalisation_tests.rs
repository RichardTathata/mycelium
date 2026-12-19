//! Plan row SR2 (`docs/plans/external-security-review-2026-12-17.md`): **URL normalisation and authorisation
//! agree.** Two request URLs the router resolves to one handler get one authorisation decision. A URL that
//! differs from a route's canonical form by percent-encoding an unreserved character, `%2F` for `/`, `//`,
//! `/./`, `seg/../`, a trailing slash, letter case, a `;param`, a backslash or `%00` either resolves to no
//! handler (404 or 405) or reaches the canonical form's handler under the same decision. Reaching a handler
//! under a weaker decision never happens.
//!
//! What is driven: the gateway's own router as [`build_gateway`](super::build_gateway) assembles it, with its
//! real credential layers, in process (no listener): the library's route table, the `/gateway` nest, A2A in an
//! `a2a` build, and a companion-shaped pair — a router merged with `with_http_routes` holding one route under
//! `/gateway/`, and a [`DeclaredRoutes`](crate::DeclaredRoutes) holding one public route and one gated one.
//! The only thing added is a test-side layer, outermost on every route (axum's `Router::layer`, which runs after
//! routing), that stamps the pattern the router matched (`MatchedPath`) on the response; the companion handlers
//! also name themselves in a header. Neither is consulted by any gate.
//!
//! The route patterns come from the route tables SR1 introduced (`library_routes`, `A2A_ROUTES`, the declared
//! companion's table) plus eight of the `/gateway` nest's patterns, which have no table of their own and are listed
//! by hand in `NEST`, one per shape. A path parameter is a short name or a companion's RPC kind
//! (`blackboard.b.post`), so `companion_kind_gate`'s decision on the kind routes is compared too. Each request is sent with no bearer, with a bearer that lacks the route's scope
//! (`compliance` builds only: without `compliance` no scope is checked anywhere), and with one that holds it.

#[cfg(feature = "compliance")]
use super::authz::required_scope;
use super::{build_gateway, ExtraRoutes, RoutePolicy};
use crate::test_util::alloc_port;
use crate::{GossipAgent, GossipConfig, NodeId};
use axum::body::Body;
use axum::extract::{MatchedPath, Request};
use axum::http::{header::AUTHORIZATION, HeaderValue, Method};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::Router;
use proptest::prelude::*;
use proptest::test_runner::{Config as ProptestConfig, FileFailurePersistence, RngSeed, TestCaseError, TestRunner};
use tokio::sync::watch;

/// The response header the test's outer `Router::layer` stamps: the pattern the router matched.
const ROUTE: &str = "x-sr2-route";
/// The response header the companion handlers name themselves in.
const HANDLER: &str = "x-sr2-handler";
/// The bearer that holds every scope the routes under test require (the legacy token, `*`, without `compliance`).
const HOLDER: &str = "sr2-holder";
/// The bearer that holds none of them (`compliance` only).
#[cfg(feature = "compliance")]
const LACKER: &str = "sr2-lacker";

/// The companion's route under `/gateway/`, merged with `with_http_routes` and so declared nothing.
const COMPANION_GATEWAY: &str = "/gateway/companion/{item}";
const COMPANION_PUBLIC: &str = "/companion/status";
const COMPANION_GATED: &str = "/companion/report";
const COMPANION_SCOPE: &str = "companion:read";

/// The `/gateway` nest's patterns under test, one per shape: a literal, two parameters, a parameter under
/// another method, a body route, a stream. Their handlers answer an unstarted node without waiting.
const NEST: &[&str] = &[
    "/gateway/kv/keys",
    "/gateway/guarantees",
    "/gateway/shard/{ns}/{name}",
    "/gateway/capability/{handle_id}",
    "/gateway/signal/emit",
    "/gateway/mailbox/{kind}",
    "/gateway/signal/sse/{kind}",
    #[cfg(feature = "tls")]
    "/gateway/grants/{agent}/{request}",
];

/// One instance of the blackboard's `blackboard.{ns}.{op}` family (`companion_kind_family`), not a kind constant of its
/// own: on a route that takes a kind in its path (`PATH_KIND_ROUTES`), `companion_kind_gate` requires `board:read`,
/// which the holder does not hold. Named as a family sample so `substrate_kind_tests`' scan of `…KIND…` constants
/// does not read it as a new kind; that test states that the format-built families are gated by family scope.
const BLACKBOARD_FAMILY_SAMPLE: &str = "blackboard.b.post";

/// One route under test: its pattern and the method its canonical form resolves under.
#[derive(Clone, Debug)]
struct Route {
    pattern: String,
    method:  Method,
}

impl Route {
    /// The pattern's literal segments: the only ones letter case is a spelling of. A parameter's value is
    /// case-sensitive by design (a kind, a key, a slot), so upper-casing it names another value.
    fn literals(&self) -> Vec<String> {
        self.pattern.split('/').filter(|s| !s.is_empty() && !s.contains('{')).map(str::to_owned).collect()
    }
}

/// What one request came back with, as far as the oracle reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Outcome {
    status:  u16,
    route:   Option<String>,
    handler: Option<String>,
}

/// The authorisation decision a status shows: refused for want of a credential, refused for want of a scope, or
/// let through to the handler (whatever the handler then answered).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Decision {
    Unauthenticated,
    Forbidden,
    Passed,
}

impl Outcome {
    fn decision(&self) -> Decision {
        match self.status {
            401 => Decision::Unauthenticated,
            403 => Decision::Forbidden,
            _ => Decision::Passed,
        }
    }

    /// Resolved to no handler: the router's 405 (a path it matched, under a method it does not serve), or its 404,
    /// with no route matched and no handler named.
    fn unresolved(&self) -> bool {
        self.status == 405 || (self.status == 404 && self.route.is_none() && self.handler.is_none())
    }
}

struct Fixture {
    app:    Router,
    routes: Vec<Route>,
    // Kept alive: the gateway's state holds the receiver, and the agent owns what the context points at.
    _shutdown: watch::Sender<bool>,
    _agent:    GossipAgent,
}

async fn companion_handler(name: &'static str) -> Response {
    ([(HANDLER, name)], name).into_response()
}

/// The test-side stamp: the pattern the router matched, on the response. Outermost on every route, so it sees
/// `MatchedPath` and the response the gate (and, past it, the handler) produced; on the router's own 404 there is
/// no route, and no stamp.
async fn stamp(request: Request, next: Next) -> Response {
    let matched = request.extensions().get::<MatchedPath>().map(|m| m.as_str().to_owned());
    let mut response = next.run(request).await;
    if let Some(m) = matched {
        response.headers_mut().insert(ROUTE, HeaderValue::from_str(&m).expect("a pattern is a header value"));
    }
    response
}

impl Fixture {
    async fn build() -> Self {
        let gossip_port = alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = gossip_port;
        cfg.http_port = Some(alloc_port());

        let declared = crate::DeclaredRoutes::new()
            .public(COMPANION_PUBLIC, "a companion's status page (SR2's fixture)",
                axum::routing::get(|| companion_handler("companion-public")))
            .gated(COMPANION_GATED, COMPANION_SCOPE, axum::routing::get(|| companion_handler("companion-gated")));
        let undeclared = Router::new()
            .route(COMPANION_GATEWAY, axum::routing::get(|| companion_handler("companion-gateway")));

        // The patterns: SR1's tables, the nest, the companion's.
        let mut patterns: Vec<(String, Option<RoutePolicy>)> = super::library_routes().table().iter()
            .map(|r| (r.path.clone(), Some(r.policy))).collect();
        #[cfg(feature = "a2a")]
        patterns.extend(super::A2A_ROUTES.iter().map(|(p, policy)| ((*p).to_owned(), Some(*policy))));
        patterns.extend(declared.table().iter().map(|r| (r.path.clone(), Some(r.policy))));
        patterns.extend(NEST.iter().map(|p| ((*p).to_owned(), None)));
        patterns.push((COMPANION_GATEWAY.to_owned(), None));

        // The credential model: the holder carries every scope the routes require, read from where the gate
        // reads it — a declared route's own scope, `required_scope`'s for every other — and the lacker none.
        #[cfg(feature = "compliance")]
        {
            let probe_methods = [Method::GET, Method::POST, Method::DELETE, Method::PUT];
            let mut scopes: Vec<String> = Vec::new();
            for (p, policy) in &patterns {
                match policy {
                    Some(RoutePolicy::Gated { scope }) => scopes.push((*scope).to_owned()),
                    Some(_) => {}
                    None => scopes.extend(probe_methods.iter().map(|m| required_scope(m, p).to_owned())),
                }
            }
            scopes.sort();
            scopes.dedup();
            assert!(!scopes.iter().any(|s| s == "*"), "the holder names its scopes; it is not a wildcard");
            cfg.gateway_scoped_tokens = vec![
                crate::GatewayToken { token: HOLDER.into(), scopes },
                crate::GatewayToken { token: LACKER.into(), scopes: vec!["sr2:none".into()] },
            ];
        }
        #[cfg(not(feature = "compliance"))]
        {
            cfg.gateway_auth_token = Some(HOLDER.into());
        }

        let agent = GossipAgent::new(NodeId::new("127.0.0.1", gossip_port).unwrap(), cfg);
        #[cfg(feature = "a2a")]
        let agent = agent.with_a2a();
        agent.with_declared_routes(declared);
        agent.with_http_routes(undeclared);
        let extra: Option<ExtraRoutes> = agent.extra_routes.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let (shutdown, shutdown_rx) = watch::channel(false);
        let built = build_gateway(std::sync::Arc::clone(agent.task_ctx_for_tests()), shutdown_rx, extra)
            .expect("the gateway's router assembles");
        let app = built.app.layer(middleware::from_fn(stamp));

        let mut fixture = Fixture { app, routes: Vec::new(), _shutdown: shutdown, _agent: agent };
        // Each pattern's method: the first its canonical form resolves under. Probed with the holder's bearer: on
        // the merged router another method is gated, so without one a 401 would hide the router's 405.
        for (pattern, _) in patterns {
            let path = instantiate(&pattern, &["c0".into(), "c1".into(), "c2".into()]);
            let mut found = None;
            for method in [Method::GET, Method::POST, Method::DELETE, Method::PUT] {
                let out = fixture.send(&method, &path, Some(HOLDER)).await.expect("a canonical path is a URI");
                if out.status != 405 {
                    found = Some(method);
                    break;
                }
            }
            let method = found.unwrap_or_else(|| panic!("{pattern} resolves under some method"));
            fixture.routes.push(Route { pattern, method });
        }
        fixture
    }

    /// One request, in process. `None` when the target is not a URI at all: hyper refuses such a request line
    /// with 400 before any router sees it, so it resolves to nothing.
    async fn send(&self, method: &Method, path: &str, bearer: Option<&str>) -> Option<Outcome> {
        use tower_service::Service as _;
        let uri: axum::http::Uri = path.parse().ok()?;
        let mut builder = axum::http::Request::builder().method(method.clone()).uri(uri);
        if let Some(b) = bearer {
            builder = builder.header(AUTHORIZATION, format!("Bearer {b}"));
        }
        let request = builder.body(Body::empty()).expect("a request");
        let mut svc = self.app.clone();
        std::future::poll_fn(|cx| <Router as tower_service::Service<axum::http::Request<Body>>>::poll_ready(&mut svc, cx))
            .await
            .expect("a router is always ready");
        let response = svc.call(request).await.expect("a router's error is Infallible");
        let header = |name: &str| response.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
        // The body is dropped unread: a stream route's body never ends.
        Some(Outcome { status: response.status().as_u16(), route: header(ROUTE), handler: header(HANDLER) })
    }

    /// The guard against a blind oracle: every canonical form's stamp names its own pattern. A wrapper in front of
    /// routing would lose `MatchedPath`, every outcome would read `route: None`, and failures would mislead.
    async fn not_blind(&self) -> Result<(), String> {
        let params: Vec<String> = vec!["c0".into(), "c1".into(), "c2".into()];
        for route in &self.routes {
            let out = self.send(&route.method, &instantiate(&route.pattern, &params), Some(HOLDER)).await
                .expect("a canonical path is a URI");
            if out.route.as_deref() != Some(route.pattern.as_str()) {
                return Err(format!("the oracle is blind: the canonical {} {} came back stamped {:?}, not with its own \
                    pattern — something in front of the router hides `MatchedPath`", route.method, route.pattern, out.route));
            }
        }
        Ok(())
    }

    /// The bearers each request is sent with: none, one lacking the route's scope (`compliance` only), one
    /// holding it.
    fn bearers() -> Vec<Option<&'static str>> {
        #[cfg(feature = "compliance")]
        let bearers = vec![None, Some(LACKER), Some(HOLDER)];
        #[cfg(not(feature = "compliance"))]
        let bearers = vec![None, Some(HOLDER)];
        bearers
    }

    /// The oracle, for one route, its canonical path and one mutated form, under every bearer. `Ok` carries how
    /// many of the requests the mutated form resolved to a route (and so were compared with the canonical's).
    async fn check(&self, route: &Route, canonical: &str, mutated: &str, form: &str) -> Result<usize, String> {
        let mut resolved = 0;
        for bearer in Self::bearers() {
            let c = self.send(&route.method, canonical, bearer).await.expect("a canonical path is a URI");
            let Some(m) = self.send(&route.method, mutated, bearer).await else { continue };
            if m.unresolved() {
                continue;
            }
            let who = bearer.unwrap_or("no bearer");
            if m.decision() == Decision::Passed && c.decision() != Decision::Passed {
                return Err(format!(
                    "{form}: {} {mutated} reached a handler under a weaker decision than {canonical} ({who}): \
                     canonical {c:?}, mutated {m:?}", route.method));
            }
            if m.route != c.route || m.handler != c.handler || m.decision() != c.decision() {
                return Err(format!(
                    "{form}: {} {mutated} is neither unresolved nor the canonical {canonical}'s handler under its \
                     decision ({who}): canonical {c:?}, mutated {m:?}", route.method));
            }
            resolved += 1;
        }
        Ok(resolved)
    }
}

/// A pattern made concrete: the k-th parameter (wildcards included) takes `params[k % len]`.
fn instantiate(pattern: &str, params: &[String]) -> String {
    let mut out = String::new();
    let mut rest = pattern;
    let mut k = 0;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let close = rest[open..].find('}').expect("a closed parameter") + open;
        out.push_str(&params[k % params.len()]);
        k += 1;
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    out
}

/// The spellings a URL can differ by. Each position is taken modulo the candidates the path offers; a path that
/// offers none is left unchanged.
#[derive(Clone, Copy, Debug)]
enum Mutation {
    /// An unreserved character (`ALPHA DIGIT - . _ ~`) percent-encoded, in upper- or lower-case hex: the `at`-th
    /// such character of the `seg`-th segment, a parameter's segment when `in_param` and the path has one.
    PercentUnreserved { seg: usize, at: usize, lower: bool, in_param: bool },
    /// An escape from a parameter to a public probe: the `target`-th parameter's value replaced with enough
    /// `..` to climb to the root and then a public path (`..%2F..%2Fhealth`), or, with `append`, the climb and the
    /// public path appended after it (`p0/../../health`, for a wildcard). `encoded` writes the separators `%2F`.
    /// The router may resolve the result to the canonical's route with the parameter holding `../`; the decision
    /// must then be the canonical's. A companion's kind is never replaced (another kind is another value).
    Escape { target: usize, encoded: bool, append: bool },
    /// A separator other than the leading one written `%2F`.
    EncodedSlash(usize),
    /// A separator doubled: `//`.
    DoubleSlash(usize),
    /// `/./` in place of a separator.
    DotSegment(usize),
    /// `/sr2/../` in place of a separator.
    DotDot(usize),
    TrailingSlash,
    /// A literal segment's letters upper-cased (a parameter's value is another value in upper case, not another
    /// spelling).
    UpperCase(usize),
    /// `;p=1` at a segment's end.
    SemicolonParam(usize),
    /// A separator other than the leading one written `\`.
    Backslash(usize),
    /// A separator other than the leading one written `%5C`.
    EncodedBackslash(usize),
    /// `%00` at a segment's end.
    Nul(usize),
}

/// The public probes an escape aims at.
const PUBLIC_PROBES: &[&str] = &["health", "ready", "stats", "metrics"];

/// The indices of the segments that are not one of the pattern's literals: its parameters' values.
fn param_segments(path: &str, literals: &[String]) -> Vec<usize> {
    let s = slashes(path);
    (0..s.len()).filter(|&k| !literals.iter().any(|l| *l == path[s[k] + 1..segment_end(path, k)])).collect()
}

/// The byte offsets of the path's separators.
fn slashes(path: &str) -> Vec<usize> {
    path.match_indices('/').map(|(i, _)| i).collect()
}

/// The byte offset where the segment after the `seg`-th separator ends.
fn segment_end(path: &str, seg: usize) -> usize {
    let s = slashes(path);
    let start = s[seg % s.len()] + 1;
    path[start..].find('/').map_or(path.len(), |i| start + i)
}

impl Mutation {
    fn apply(self, path: &str, literals: &[String]) -> String {
        let s = slashes(path);
        let inner = &s[1..];
        let replace = |at: usize, with: &str| format!("{}{with}{}", &path[..at], &path[at + 1..]);
        let insert = |at: usize, with: &str| format!("{}{with}{}", &path[..at], &path[at..]);
        match self {
            Mutation::PercentUnreserved { seg, at, lower, in_param } => {
                let params = param_segments(path, literals);
                let k = if in_param && !params.is_empty() { params[seg % params.len()] } else { seg % s.len() };
                let (start, end) = (s[k] + 1, segment_end(path, k));
                let candidates: Vec<usize> = path[start..end].char_indices()
                    .filter(|(_, c)| c.is_ascii_alphanumeric() || "-._~".contains(*c))
                    .map(|(i, _)| start + i).collect();
                if candidates.is_empty() { return path.to_owned(); }
                let i = candidates[at % candidates.len()];
                let enc = format!("%{:02X}", path.as_bytes()[i]);
                replace(i, &if lower { enc.to_ascii_lowercase() } else { enc })
            }
            Mutation::EncodedSlash(n) if !inner.is_empty() => replace(inner[n % inner.len()], "%2F"),
            Mutation::Backslash(n) if !inner.is_empty() => replace(inner[n % inner.len()], "\\"),
            Mutation::EncodedBackslash(n) if !inner.is_empty() => replace(inner[n % inner.len()], "%5C"),
            Mutation::EncodedSlash(_) | Mutation::Backslash(_) | Mutation::EncodedBackslash(_) => path.to_owned(),
            Mutation::DoubleSlash(n) => insert(s[n % s.len()], "/"),
            Mutation::DotSegment(n) => insert(s[n % s.len()], "/."),
            Mutation::DotDot(n) => insert(s[n % s.len()], "/sr2/.."),
            Mutation::TrailingSlash => format!("{path}/"),
            Mutation::UpperCase(n) => {
                let candidates: Vec<usize> = (0..s.len()).filter(|&k| {
                    let end = segment_end(path, k);
                    literals.iter().any(|l| *l == path[s[k] + 1..end])
                }).collect();
                if candidates.is_empty() { return path.to_owned(); }
                let end = segment_end(path, candidates[n % candidates.len()]);
                let start = path[..end].rfind('/').expect("a separator") + 1;
                format!("{}{}{}", &path[..start], path[start..end].to_ascii_uppercase(), &path[end..])
            }
            Mutation::SemicolonParam(n) => insert(segment_end(path, n), ";p=1"),
            Mutation::Escape { target, encoded, append } => {
                let params = param_segments(path, literals);
                if params.is_empty() { return path.to_owned(); }
                let k = params[target % params.len()];
                let public = PUBLIC_PROBES[target % PUBLIC_PROBES.len()];
                let sep = if encoded { "%2F" } else { "/" };
                let climb = k + 2;
                let (start, end) = (s[k] + 1, segment_end(path, k));
                // A companion's kind decides its own scope, so replacing it names another kind, not another
                // spelling: the climb is appended after it instead.
                if append || path[start..end] == *BLACKBOARD_FAMILY_SAMPLE {
                    let tail = format!("{}{sep}{public}", format!("{sep}..").repeat(climb));
                    format!("{}{tail}{}", &path[..end], &path[end..])
                } else {
                    let value = format!("{}{public}", format!("..{sep}").repeat(climb));
                    format!("{}{value}{}", &path[..start], &path[end..])
                }
            }
            Mutation::Nul(n) => insert(segment_end(path, n), "%00"),
        }
    }
}

fn mutation() -> impl Strategy<Value = Mutation> {
    // Positions lean to the path's start: the first segment names the family a path belongs to (`/gateway/`,
    // `/federation/`, a public probe), which is what a prefix test would read.
    let at = prop_oneof![3 => 0..8usize, 1 => 0..64usize];
    prop_oneof![
        2 => (at.clone(), at.clone(), any::<bool>(), any::<bool>())
            .prop_map(|(seg, at, lower, in_param)| Mutation::PercentUnreserved { seg, at, lower, in_param }),
        2 => (at.clone(), any::<bool>(), any::<bool>())
            .prop_map(|(target, encoded, append)| Mutation::Escape { target, encoded, append }),
        1 => at.clone().prop_map(Mutation::EncodedSlash),
        1 => at.clone().prop_map(Mutation::DoubleSlash),
        1 => at.clone().prop_map(Mutation::DotSegment),
        1 => at.clone().prop_map(Mutation::DotDot),
        1 => Just(Mutation::TrailingSlash),
        1 => at.clone().prop_map(Mutation::UpperCase),
        1 => at.clone().prop_map(Mutation::SemicolonParam),
        1 => at.clone().prop_map(Mutation::Backslash),
        1 => at.clone().prop_map(Mutation::EncodedBackslash),
        1 => at.prop_map(Mutation::Nul),
    ]
}

/// One generated case: a route, its parameters' values, and one to three mutations applied in turn.
#[derive(Clone, Debug)]
struct Case {
    route:     usize,
    params:    Vec<String>,
    /// On a route that takes a kind, every parameter is the companion's kind.
    kind:      bool,
    mutations: Vec<Mutation>,
}

fn case() -> impl Strategy<Value = Case> {
    (
        0..1024usize,
        proptest::collection::vec(prop_oneof![4 => "[a-z][a-z0-9]{0,4}", 1 => Just(BLACKBOARD_FAMILY_SAMPLE.to_owned())], 3),
        any::<bool>(),
        proptest::collection::vec(mutation(), 1..=3),
    ).prop_map(|(route, params, kind, mutations)| Case { route, params, kind, mutations })
}

/// SR2 promise 1, the property. A fixed seed keeps the run the same on every machine; a failing case is kept in
/// `proptest-regressions/agent/http/route_normalisation_tests.txt` and replayed first.
#[test]
fn normalised_and_canonical_urls_get_the_same_decision() {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let fixture = rt.block_on(Fixture::build());
    if let Err(blind) = rt.block_on(fixture.not_blind()) {
        panic!("{blind}");
    }
    let config = ProptestConfig {
        cases: 512,
        rng_seed: RngSeed::Fixed(0x5352_3200),
        source_file: Some(file!()),
        failure_persistence: Some(Box::new(FileFailurePersistence::SourceParallel("proptest-regressions"))),
        ..ProptestConfig::default()
    };
    let mut runner = TestRunner::new(config);
    let result = runner.run(&case(), |case| {
        let route = &fixture.routes[case.route % fixture.routes.len()];
        let params = if case.kind && route.pattern.contains("{kind}") { vec![BLACKBOARD_FAMILY_SAMPLE.to_owned(); 3] } else { case.params.clone() };
        let canonical = instantiate(&route.pattern, &params);
        let literals = route.literals();
        let mutated = case.mutations.iter().fold(canonical.clone(), |p, m| m.apply(&p, &literals));
        let form = format!("{:?}", case.mutations);
        rt.block_on(fixture.check(route, &canonical, &mutated, &form)).map(drop).map_err(TestCaseError::fail)
    });
    if let Err(e) = result {
        panic!("{e}");
    }
}

/// SR2 promise 2: the listed forms as explicit cases, over every route under test and every position each form
/// offers, so a regression names its form, route and path.
#[test]
fn a_fixed_table_of_known_confusions_is_unresolved_or_equal() {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let fixture = rt.block_on(Fixture::build());
    if let Err(blind) = rt.block_on(fixture.not_blind()) {
        panic!("{blind}");
    }
    let params: Vec<String> = vec!["p0".into(), "p1".into(), "p2".into()];
    let kinds: Vec<String> = vec![BLACKBOARD_FAMILY_SAMPLE.into(); 3];
    let mut checked = 0usize;
    let mut resolved = 0usize;
    let mut failures = Vec::new();
    // Every route with short names for its parameters, and each kind route with a companion's kind as well.
    let instances = fixture.routes.iter().flat_map(|r| {
        let with_kind = r.pattern.contains("{kind}").then(|| (r, instantiate(&r.pattern, &kinds)));
        std::iter::once((r, instantiate(&r.pattern, &params))).chain(with_kind)
    });
    for (route, canonical) in instances {
        let literals = route.literals();
        let n = slashes(&canonical).len();
        let mut forms: Vec<Mutation> = vec![Mutation::TrailingSlash];
        for k in 0..n {
            for at in 0..segment_end(&canonical, k) - slashes(&canonical)[k] - 1 {
                for lower in [false, true] {
                    forms.push(Mutation::PercentUnreserved { seg: k, at, lower, in_param: false });
                }
            }
        }
        for target in 0..PUBLIC_PROBES.len() {
            for (encoded, append) in [(false, false), (true, false), (false, true), (true, true)] {
                forms.push(Mutation::Escape { target, encoded, append });
            }
        }
        for i in 0..n {
            forms.extend([
                Mutation::EncodedSlash(i), Mutation::DoubleSlash(i), Mutation::DotSegment(i), Mutation::DotDot(i),
                Mutation::UpperCase(i), Mutation::SemicolonParam(i), Mutation::Backslash(i),
                Mutation::EncodedBackslash(i), Mutation::Nul(i),
            ]);
        }
        for form in forms {
            let mutated = form.apply(&canonical, &literals);
            if mutated == canonical {
                continue;
            }
            checked += 1;
            match rt.block_on(fixture.check(route, &canonical, &mutated, &format!("{form:?}"))) {
                Ok(n) => resolved += n,
                Err(e) => failures.push(e),
            }
        }
    }
    // The forms named in the plan, spelled out, on the companion's `/gateway/` route and a public one.
    let named: Vec<(&str, &str, &str)> = vec![
        ("an encoded unreserved character", "/gateway/companion/p0", "/%67ateway/companion/p0"),
        ("an encoded separator",            "/gateway/companion/p0", "/gateway%2Fcompanion/p0"),
        ("a doubled leading separator",     "/gateway/companion/p0", "//gateway/companion/p0"),
        ("a dot segment",                   "/gateway/companion/p0", "/./gateway/companion/p0"),
        ("a dot-dot segment",               "/gateway/companion/p0", "/x/../gateway/companion/p0"),
        ("a trailing slash",                "/gateway/companion/p0", "/gateway/companion/p0/"),
        ("letter case",                     "/gateway/companion/p0", "/GATEWAY/companion/p0"),
        ("a ;param",                        "/gateway/companion/p0", "/gateway;p=1/companion/p0"),
        ("a backslash",                     "/gateway/companion/p0", "/gateway\\companion/p0"),
        ("an encoded backslash",            "/gateway/companion/p0", "/gateway%5Ccompanion/p0"),
        ("a NUL",                           "/gateway/companion/p0", "/gateway%00/companion/p0"),
        ("an escape from a public route",   "/companion/status",     "/companion/status/../../gateway/companion/p0"),
        ("an escape from a capability URL", "/bulk/p0",              "/bulk/p0/../../gateway/kv/keys"),
        ("an encoded dot segment",          "/gateway/companion/p0", "/%2e/gateway/companion/p0"),
        ("an encoded dot-dot segment",      "/gateway/companion/p0", "/x/%2e%2e/gateway/companion/p0"),
        ("an upper-hex dot-dot segment",    "/gateway/companion/p0", "/gateway/%2E%2E/gateway/companion/p0"),
        ("a double-encoded separator",      "/gateway/companion/p0", "/gateway%252Fcompanion/p0"),
        ("a double-encoded character",      "/gateway/companion/p0", "/%2567ateway/companion/p0"),
        ("lower-case hex",                  "/gateway/companion/p0", "/gateway/compa%6eion/p0"),
        ("an encoded dot in a kind",        "/gateway/signal/sse/blackboard.b.post", "/gateway/signal/sse/blackboard%2eb%2Epost"),
        ("a ;param after a kind",           "/signals/blackboard.b.post", "/signals/blackboard.b.post;p=1"),
        // Escapes from a gated route's parameter to a public probe: the router keeps the gated route, with the
        // parameter holding `../`, so the decision must stay the gated one.
        ("an escape through a parameter",   "/gateway/companion/p0", "/gateway/companion/..%2F..%2Fhealth"),
        ("an escape through a kind",        "/signals/p0",           "/signals/..%2F..%2Fhealth"),
    ];
    // The wildcard escapes exist only where the consensus routes are built.
    #[cfg(feature = "consensus")]
    let wildcard: &[(&str, &str, &str)] = &[
        ("an escape through a wildcard",    "/consensus/p0",         "/consensus/p0/../../health"),
        ("an escape through a wildcard's encoded separators", "/consensus/p0", "/consensus/p0%2F..%2F..%2Fhealth"),
    ];
    #[cfg(not(feature = "consensus"))]
    let wildcard: &[(&str, &str, &str)] = &[];
    for (form, canonical, mutated) in named.iter().chain(wildcard).copied() {
        let route = fixture.routes.iter()
            .find(|r| instantiate(&r.pattern, &params) == *canonical || instantiate(&r.pattern, &kinds) == *canonical)
            .unwrap_or_else(|| panic!("{canonical} is a route under test"));
        checked += 1;
        match rt.block_on(fixture.check(route, canonical, mutated, form)) {
            Ok(n) => resolved += n,
            Err(e) => failures.push(e),
        }
    }
    assert!(checked > 100, "the table checks every form on every route ({checked})");
    // Some forms do resolve — a parameter's encoded character, anything under `/consensus/{*slot}` — so the
    // same-handler arm of the oracle is exercised, not only the unresolved one.
    assert!(resolved > 0, "some mutated forms resolve to their canonical's route ({resolved} of {checked})");
    eprintln!("SR2 table: {checked} forms checked, {resolved} requests resolved to a route, over {} routes", fixture.routes.len());
    assert!(failures.is_empty(), "{} of {checked} forms disagree:\n{}", failures.len(), failures.join("\n"));

    // The oracle is not vacuous: the credential model is live on the companion's `/gateway/` route, its handler
    // names itself, and (compliance) the companion kind is refused where the holder lacks its family scope.
    let gw = fixture.routes.iter().find(|r| r.pattern == COMPANION_GATEWAY).expect("the companion's route");
    let canonical_gw = instantiate(COMPANION_GATEWAY, &params);
    let no_bearer = rt.block_on(fixture.send(&gw.method, &canonical_gw, None)).unwrap();
    assert_eq!((no_bearer.status, no_bearer.route.as_deref()), (401, Some(COMPANION_GATEWAY)), "{no_bearer:?}");
    let holder = rt.block_on(fixture.send(&gw.method, &canonical_gw, Some(HOLDER))).unwrap();
    assert_eq!((holder.status, holder.handler.as_deref()), (200, Some("companion-gateway")), "{holder:?}");
    #[cfg(feature = "compliance")]
    {
        assert_eq!(rt.block_on(fixture.send(&gw.method, &canonical_gw, Some(LACKER))).unwrap().status, 403);
        let sse = format!("/gateway/signal/sse/{BLACKBOARD_FAMILY_SAMPLE}");
        assert_eq!(rt.block_on(fixture.send(&Method::GET, &sse, Some(HOLDER))).unwrap().status, 403,
            "the holder lacks `board:read`, so the companion's kind is refused on the stream");
        assert_eq!(rt.block_on(fixture.send(&Method::GET, "/gateway/signal/sse/p0", Some(HOLDER))).unwrap().status, 200);
    }
}
