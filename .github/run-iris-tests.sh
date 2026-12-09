#!/usr/bin/env bash
# Runs Iris's active test suite with workspace feature unification (`iris-core/test-support`)
# and nextest per-test process isolation, skipping inherited upstream UI layout suites and
# junction-creation tests that require special filesystem privileges.
set -euo pipefail

IRIS_TEST_FILTER='
  package(iris-archive-component)
  | package(iris-formats)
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
          | test(/^extensions::/)
          | test(/^video_conversion::/)
          | test(/^tests::top_bar::omnibox_file_formats_follow_the_query_to_results_and_can_be_edited$/)
          | test(/^uninstall::/)
          | test(/^tests::archive_password::/)
          | test(/^home::tests::/)
          | test(/^launcher::/)
          | test(/^op_center::/)
          | test(/^plugins::/)
          | test(/^settings::index_settings_tests::/)
          | test(/^tests::listing::marquee/)
          | test(/^tests::bitlocker::/)
          | test(/^tests::top_bar::(default_actions_beside_views_and_up_between_back_and_refresh|right_split_keeps_a_single_address_action_outside_overflow|layout_editor_moves_file_actions_between_bars|layout_editor_keeps_folded_actions_in_the_overflow|manual_sidebar_toggle_continues_from_the_visible_width)$/)
          | test(/^tests::top_bar::acrylic_sidebar_peek_preserves_the_pane_and_retracts_from_its_current_width$/)
          | test(/^tests::favorites::favorites_keep_six_rows_and_move_extras_to_more$/)
          | test(/^tests::favorites::favorites_fold_smoothly_both_when_resized_and_from_the_heading$/)
          | test(/^tests::motion::(notices_fade_out_when_they_go_away|cancelled_confirmation_fades_out|reduced_motion_leaves_no_ghosts)$/)
          | test(/^tests::popup_menus::a_settings_dropdown_closes_on_a_press_beside_it$/)
          | test(/^tests::toast_layout::a_long_error_gets_the_whole_width_and_a_short_notice_stays_on_one_line$/)
          | test(/^tests::windows::new_window_defaults_to_home_with_horizontal_tabs$/)
          | test(/^tests::quick_look::quick_look_copies_dragged_text_and_select_all$/)
          | test(/^tests::quick_look_video::(opening_a_video_shows_the_player|quick_look_drawer_fades_without_moving_video_seek|quick_look_keeps_scrolled_rows_in_place_across_media_types|switching_items_closes_the_video|double_click_toggles_fullscreen)$/)
          | test(/^tests::top_bar::quick_look_drawer_scrolls_all_items_and_pauses_while_browsing$/)
          | test(/^tests::preview_shelf::google_status_is_shown_outside_windows_cloud_files_roots$/)
          | test(/^tests::recycle_bin::/)
          | test(/^tests::search_select::/)
          | test(/^tests::settings_search::/)
          | test(/^tests::settings_page::first_run_card_/)
          | test(/^tests::tests_commands::/)
          | test(/^tests::tests_onboarding::/)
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
