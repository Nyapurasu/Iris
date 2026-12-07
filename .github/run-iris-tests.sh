#!/usr/bin/env bash
# Runs Iris's active test suite with workspace feature unification (`iris-core/test-support`)
# and nextest per-test process isolation, skipping inherited upstream UI layout suites and
# junction-creation tests that require special filesystem privileges.
set -euo pipefail

IRIS_TEST_FILTER='
  package(iris-formats)
  | package(iris-notes)
  | package(iris-plugin-api)
  | package(iris-remote)
  | package(iris-ui)
  | package(iris-launcher-plugin)
  | package(xtask)
  | (
      package(iris-core)
      & not test(/^folder_handler::tests::a_registration_through_a_junction_is_this_exe$/)
      & not test(/^link::tests::junction_target_is_read_without_following$/)
      & not test(/^winfs::tests::listing_matches_std$/)
    )
  | (
      package(iris-app)
      & (
          test(/^api::tests::/)
          | test(/^build_info::license_tests::/)
          | test(/^cli::arg_tests::/)
          | test(/^explorer::batch_rename::/)
          | test(/^explorer::drop_policy::/)
          | test(/^explorer::gestures::/)
          | test(/^launcher::/)
          | test(/^op_center::/)
          | test(/^plugins::/)
          | test(/^settings::index_settings_tests::/)
          | test(/^tests::listing::marquee/)
          | test(/^tests::settings_search::/)
          | test(/^tests::tests_commands::/)
          | test(/^tests::whats_new::the_about_links_open_the_iris_repository$/)
          | test(/^update::tests::/)
          | test(/^update_sig::tests::/)
          | test(/^whats_new::tests::/)
          | test(/^workspace::menuprefs::/)
        )
    )
'

if [ "${1:-}" = "--coverage" ]; then
  exec cargo llvm-cov nextest --locked --workspace --profile ci --lcov --output-path lcov.info -E "$IRIS_TEST_FILTER"
else
  exec cargo nextest run --locked --workspace --profile ci -E "$IRIS_TEST_FILTER"
fi
