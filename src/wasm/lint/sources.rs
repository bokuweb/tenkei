//! The packages that export test functions, and the packages known to export none.
//! The tables follow `@tanstack/eslint-plugin-oracles` (MIT, Kyle Mathews).

use std::collections::BTreeMap;

use oxc_allocator::Allocator;
use serde::Deserialize;

/// What an export is. A test or a suite may carry a modifier, as Jest's `xit` carries `skip`.
#[derive(Clone, Copy)]
pub(super) enum Role<'a> {
    Test(Option<&'static str>),
    Suite(Option<&'static str>),
    /// A function that returns the role.
    Factory(&'a Role<'a>),
    Namespace(&'a Table<'a>),
}

type Roles<'a> = &'a [(&'a str, Role<'a>)];

#[derive(Clone, Copy)]
pub(super) struct Table<'a> {
    groups: &'a [Roles<'a>],
    /// A registration may pass a function first, without a title.
    pub untitled: bool,
    /// Playwright's `test.skip("reason")` switches off the test that it runs in.
    pub annotates: bool,
}

impl<'a> Table<'a> {
    const fn new(groups: &'a [Roles<'a>]) -> Self {
        Self {
            groups,
            untitled: false,
            annotates: false,
        }
    }

    const fn untitled(groups: &'a [Roles<'a>]) -> Self {
        Self {
            untitled: true,
            ..Self::new(groups)
        }
    }

    const fn annotated(groups: &'a [Roles<'a>]) -> Self {
        Self {
            annotates: true,
            ..Self::new(groups)
        }
    }

    pub fn role(&self, name: &str) -> Option<Role<'a>> {
        self.groups
            .iter()
            .flat_map(|group| group.iter())
            .find(|(export, _)| *export == name)
            .map(|(_, role)| *role)
    }
}

const TEST: Role<'static> = Role::Test(None);
const SUITE: Role<'static> = Role::Suite(None);
const SKIP: Role<'static> = Role::Test(Some("skip"));
const ONLY: Role<'static> = Role::Test(Some("only"));
const TODO: Role<'static> = Role::Test(Some("todo"));
const SKIP_SUITE: Role<'static> = Role::Suite(Some("skip"));
const ONLY_SUITE: Role<'static> = Role::Suite(Some("only"));
const TEST_FACTORY: Role<'static> = Role::Factory(&TEST);

const TESTS: Roles<'static> = &[("it", TEST), ("test", TEST)];
const SUITES: Roles<'static> = &[("describe", SUITE), ("suite", SUITE)];
const BENCH: Roles<'static> = &[("bench", TEST)];
static VITEST: Table<'static> = Table::new(&[TESTS, SUITES, BENCH]);
static RUNNER: Table<'static> = Table::new(&[
    TESTS,
    SUITES,
    BENCH,
    &[("createTaskCollector", TEST_FACTORY)],
]);
static FAST_CHECK: Table<'static> = Table::new(&[TESTS]);
static FAST_CHECK_AVA: Table<'static> = Table::new(&[&[("test", TEST), ("testProp", TEST)]]);
static EFFECT: Table<'static> = Table::new(&[
    TESTS,
    SUITES,
    BENCH,
    &[
        ("effect", TEST),
        ("live", TEST),
        ("scoped", TEST),
        ("scopedLive", TEST),
        ("prop", TEST),
        ("layer", Role::Factory(&SUITE)),
        ("describeWrapped", SUITE),
    ],
]);
static PLAYWRIGHT: Table<'static> = Table::annotated(&[&[
    ("test", TEST),
    ("default", TEST),
    ("mergeTests", TEST_FACTORY),
]]);
static PLAYWRIGHT_COMPONENT: Table<'static> = Table::annotated(&[&[("test", TEST)]]);
static NODE: Table<'static> = Table::untitled(&[
    TESTS,
    SUITES,
    &[
        ("default", TEST),
        ("skip", SKIP),
        ("todo", TODO),
        ("only", ONLY),
        ("expectFailure", TEST),
    ],
]);
const JEST_ROLES: Roles<'static> = &[
    ("it", TEST),
    ("test", TEST),
    ("fit", ONLY),
    ("xit", SKIP),
    ("xtest", SKIP),
    ("describe", SUITE),
    ("fdescribe", ONLY_SUITE),
    ("xdescribe", SKIP_SUITE),
];
static JEST: Table<'static> = Table::new(&[JEST_ROLES]);
static JEST_EACH: Table<'static> = Table::new(&[&[(
    "default",
    Role::Factory(&Role::Namespace(&Table::new(&[JEST_ROLES]))),
)]]);
static MOCHA: Table<'static> =
    Table::new(&[TESTS, SUITES, &[("xit", SKIP), ("xdescribe", SKIP_SUITE)]]);
static MOCHA_STEPS: Table<'static> = Table::new(&[&[("step", TEST), ("xstep", SKIP)]]);
static AVA: Table<'static> = Table::new(&[&[("default", TEST)]]);
const TAP_ROLES: Roles<'static> = &[
    ("test", TEST),
    ("skip", SKIP),
    ("only", ONLY),
    ("todo", TODO),
];
const TAP_OBJECT: Role<'static> = Role::Namespace(&Table::untitled(&[TAP_ROLES]));
static TAP: Table<'static> =
    Table::untitled(&[TAP_ROLES, &[("default", TAP_OBJECT), ("t", TAP_OBJECT)]]);
static TAPE: Table<'static> = Table::untitled(&[&[
    ("default", TEST),
    ("test", TEST),
    ("skip", SKIP),
    ("only", ONLY),
]]);
static ZORA: Table<'static> = Table::new(&[&[("test", TEST), ("only", ONLY), ("skip", SKIP)]]);
static BRITTLE: Table<'static> = Table::untitled(&[&[
    ("default", TEST),
    ("test", TEST),
    ("solo", ONLY),
    ("skip", SKIP),
    ("todo", TODO),
]]);
static UVU: Table<'static> = Table::new(&[&[("test", TEST), ("suite", TEST_FACTORY)]]);
static BUN: Table<'static> = Table::new(&[
    TESTS,
    &[
        ("xtest", SKIP),
        ("xit", SKIP),
        ("describe", SUITE),
        ("xdescribe", SKIP_SUITE),
    ],
]);
static STD: Table<'static> = Table::new(&[TESTS, &[("describe", SUITE)]]);
const QUNIT_ROLES: Roles<'static> = &[
    ("test", TEST),
    ("module", SUITE),
    ("only", ONLY),
    ("skip", SKIP),
    ("todo", TODO),
];
const QUNIT_OBJECT: Role<'static> = Role::Namespace(&Table::new(&[QUNIT_ROLES]));
static QUNIT: Table<'static> = Table::new(&[
    QUNIT_ROLES,
    &[("default", QUNIT_OBJECT), ("QUnit", QUNIT_OBJECT)],
]);
static JAPA: Table<'static> = Table::new(&[&[("test", TEST)]]);
static LAB: Table<'static> = Table::new(&[&[(
    "script",
    Role::Factory(&Role::Namespace(&Table::new(&[
        TESTS,
        SUITES,
        &[("experiment", SUITE)],
    ]))),
)]]);

const GLOBAL_ROLES: Roles<'static> = &[
    ("fcTest", TEST),
    ("specify", TEST),
    ("context", SUITE),
    ("fit", ONLY),
    ("xit", SKIP),
    ("xtest", SKIP),
    ("xspecify", SKIP),
    ("fdescribe", ONLY_SUITE),
    ("xdescribe", SKIP_SUITE),
    ("xcontext", SKIP_SUITE),
];

/// The names that some framework exports as a test or a suite.
pub(super) static ASSUMED: Table<'static> = Table::new(&[
    TESTS,
    SUITES,
    BENCH,
    GLOBAL_ROLES,
    &[
        ("skip", SKIP),
        ("todo", TODO),
        ("only", ONLY),
        ("expectFailure", TEST),
        ("step", TEST),
        ("xstep", SKIP),
        ("solo", ONLY),
        ("testProp", TEST),
        ("effect", TEST),
        ("live", TEST),
        ("scoped", TEST),
        ("scopedLive", TEST),
        ("module", SUITE),
    ],
]);

/// The globals of the test environments. `fcTest` is the usual local name of
/// `@fast-check/vitest`'s `test`.
pub(super) static GLOBALS: Table<'static> = Table::new(&[
    TESTS,
    SUITES,
    BENCH,
    GLOBAL_ROLES,
    &[
        (
            "Deno",
            Role::Namespace(&Table::untitled(&[&[("test", TEST)]])),
        ),
        ("QUnit", QUNIT_OBJECT),
    ],
]);

/// Packages that export other functions under a test function's name.
const NON_TEST: &[&str] = &[
    "tenkei",
    "tenkei/*",
    "ramda",
    "ramda/*",
    "rambda",
    "rambdax",
    "remeda",
    "lodash",
    "lodash/*",
    "lodash-es",
    "mitata",
    "@thi.ng/*",
    "benny",
    "tinybench",
    "@tensorflow/*",
    "step",
    "chai",
    "@vitest/expect",
    "vitest/*",
    "@vitest/browser*",
    "vitest-browser-*",
    "@testing-library/*",
    "storybook/*",
    "@storybook/*",
    "cypress",
    "@wdio/globals",
    "iter-tools",
];

fn framework(specifier: &str) -> Option<&'static Table<'static>> {
    Some(match specifier {
        "vitest" | "vite-plus/test" => &VITEST,
        "@vitest/runner" => &RUNNER,
        "@fast-check/vitest" | "@fast-check/jest" => &FAST_CHECK,
        "@fast-check/ava" => &FAST_CHECK_AVA,
        "@effect/vitest" => &EFFECT,
        "@playwright/test" | "playwright/test" => &PLAYWRIGHT,
        "@jest/globals" => &JEST,
        "jest-each" => &JEST_EACH,
        "mocha" => &MOCHA,
        "mocha-steps" => &MOCHA_STEPS,
        "node:test" | "test" => &NODE,
        "ava" => &AVA,
        "tap" => &TAP,
        "tape" => &TAPE,
        "zora" => &ZORA,
        "brittle" => &BRITTLE,
        "uvu" => &UVU,
        "bun:test" => &BUN,
        "@std/testing/bdd" => &STD,
        "qunit" => &QUNIT,
        "@japa/runner" => &JAPA,
        "@hapi/lab" => &LAB,
        _ if specifier.starts_with("@playwright/experimental-ct-") => &PLAYWRIGHT_COMPONENT,
        _ if specifier.starts_with("jsr:@std/testing") => &STD,
        _ => return None,
    })
}

fn matches(pattern: &str, specifier: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => specifier.starts_with(prefix),
        None => specifier == pattern,
    }
}

/// A framework's specifier, or a role for each export.
#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum TestPackage {
    Like(String),
    Exports(BTreeMap<String, ExportRole>),
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub(super) enum ExportRole {
    Test,
    Suite,
}

/// The project's answers, which come before the tables.
pub(super) struct Sources<'a> {
    tables: Vec<(&'a str, &'a Table<'a>)>,
    non_test: &'a [String],
    /// Whether an unknown package's `it` is a test function, as is any other name that a
    /// framework exports.
    pub assume_tests: bool,
}

impl<'a> Sources<'a> {
    pub fn new(
        allocator: &'a Allocator,
        packages: &'a BTreeMap<String, TestPackage>,
        non_test: &'a [String],
        assume_tests: bool,
    ) -> Result<Self, String> {
        let table = |package: &'a TestPackage| -> Result<&'a Table<'a>, String> {
            match package {
                TestPackage::Like(name) => {
                    framework(name).ok_or_else(|| format!("Unknown test framework {name}"))
                }
                TestPackage::Exports(exports) => {
                    let roles: Vec<(&'a str, Role<'a>)> = exports
                        .iter()
                        .map(|(name, role)| {
                            let role = match role {
                                ExportRole::Test => TEST,
                                ExportRole::Suite => SUITE,
                            };
                            (name.as_str(), role)
                        })
                        .collect();
                    let roles: Roles<'a> = allocator.alloc_slice_copy(&roles);
                    Ok(allocator.alloc(Table::new(allocator.alloc([roles]))))
                }
            }
        };
        let tables = packages
            .iter()
            .map(|(pattern, package)| Ok((pattern.as_str(), table(package)?)))
            .collect::<Result<_, String>>()?;
        Ok(Self {
            tables,
            non_test,
            assume_tests,
        })
    }

    pub fn classify(&self, specifier: &str) -> Source<'a> {
        if let Some((_, table)) = self
            .tables
            .iter()
            .find(|(pattern, _)| matches(pattern, specifier))
        {
            return Source::Tests(table);
        }
        if self.non_test.iter().any(|name| matches(name, specifier)) {
            return Source::NoTests;
        }
        if let Some(table) = framework(specifier) {
            return Source::Tests(table);
        }
        if NON_TEST.iter().any(|name| matches(name, specifier)) {
            return Source::NoTests;
        }
        Source::Unknown
    }
}

pub(super) enum Source<'a> {
    Tests(&'a Table<'a>),
    NoTests,
    Unknown,
}
