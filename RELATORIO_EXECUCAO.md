# Relatório de execução - Batalha Naval P2P

| Campo                  | Valor                                                                                |
| ---------------------- | ------------------------------------------------------------------------------------ |
| Disciplina             | Redes de Computadores: Aplicação e Transporte — 2026/2                               |
| Integrantes            | Rafael Flores Blumm                                                                  |
| Linguagem do projeto   | Rust                                                                                 |
| Repositório            | [GitHub - rafaelblumm/p2p-battleship](https://github.com/rafaelblumm/p2p-battleship) |
| Documento do protocolo | `README.md`, seção _Protocolo de comunicação_                                        |
| Instruções de execução | `README.md`, seção _Como executar o projeto_                                         |

## Itens da entrega

| Item                   | Onde                                          |
| ---------------------- | --------------------------------------------- |
| Código-fonte           | Repositório acima                             |
| Documento do protocolo | `README.md`, seção "Protocolo de comunicação" |
| Instruções de execução | `README.md`, seção "Como executar o projeto"  |
| Relatório de testes    | Este documento                                |

## Tabela-resumo da comprovação

- **Data:** 02/12/2026
- **Dupla:** Camila
- **IP da dupla:**: 10.209.17.193
- **Linguagem da dupla:** Python

| Partida | Modo de execução | Arquivo de log                                         |
| ------- | ---------------- | ------------------------------------------------------ |
| 1       | Guest            | [battleship-guest.log](docs/demo/battleship-guest.log) |
| 2       | Host             | [battleship-host.log](docs/demo/battleship-host.log)   |

### Status dos testes de execução e interoperabilidade

| Papel           | Resultado | Problema e causa |
| --------------- | --------- | ---------------- |
| Anfitrião       | OK        | Nenhum           |
| Convidado       | OK        | Nenhum           |
| Queda e RETOMAR | OK        | Nenhum           |

## Prints da execução

### Conexão

Os dois jogos conectados. Primeiro como guest e segundo como host.

![Print 1 — Partida 1: conexão client](docs/demo/client_inicio.png)

![Print 1 — Partida 2: conexão host](docs/demo/host_inicio.png)

### Partida 1 em andamento

Tabuleiro da partida em andamento como guest, com a grade própria e a do oponente.

![Print 2 — Partida 1 em andamento](docs/demo/client_durante.png)

### Partida 1 terminada

Tela de fim de jogo, com `FROTA` e resultado, dos dois lados.

![Print 3 — Partida 1 terminada](docs/demo/client_fim.png)

### Partida 2 em andamento

Tabuleiro da partida em andamento como host.

![Print 4 — Partida 2 em andamento](docs/demo/host_durante.png)

### Partida 2 terminada

Tela de fim de jogo dos dois lados.

![Print 5 — Partida 2 terminada](docs/demo/host_fim.png)

### Erro tratado

Coordenada inválida ou repetida e o jogo continuando.

![Print 6 — ERRO tratado](docs/demo/coordenadas_invalidas.png)

### Queda e retomada da conexão

O momento da queda, o `RETOMAR` e a partida continuando.

![Print 7 — Queda e RETOMAR](docs/demo/erro_conexao.png)

### Log das mensagens

Trecho do log com as linhas enviadas e recebidas.

```plaintext
2026-12-02 19:43:03.192 INFO  [game] shot 14 at C1: ACERTOU
2026-12-02 19:51:16.707 INFO  [battleship_net::reader] reader stopped: read error: Connection timed out (os error 110)
2026-12-02 19:51:16.707 WARN  [battleship_net::session] session: connection #1 closed: read error: Connection timed out (os error 110)
2026-12-02 19:51:16.707 DEBUG [game] input: ConnectionLost
2026-12-02 19:51:16.707 WARN  [game] connection lost in VezDoOutro (my_seq 14, peer_seq 13), pausing
2026-12-02 19:51:16.707 WARN  [battleship_net::session] session: reconnecting, giving up in 30s
2026-12-02 19:51:42.216 INFO  [battleship_net::connection] accepted connection from 10.209.17.193:65459
2026-12-02 19:51:42.217 INFO  [battleship_net::session] session: connection #3 to 10.209.17.193:65459 attached
2026-12-02 19:51:42.217 DEBUG [game] input: Reconnected
2026-12-02 19:51:42.217 INFO  [game] reconnected, sending RETOMAR
2026-12-02 19:51:42.217 INFO  [wire] SEND RETOMAR 14 13
2026-12-02 19:51:42.217 INFO  [wire] RECV RETOMAR 14 14
2026-12-02 19:51:42.218 DEBUG [game] input: Received(Retomar { last_sent: 14, last_received: 14 })
2026-12-02 19:51:42.218 INFO  [game] peer RETOMAR 14 14; mine: my_seq 14, peer_seq 13
2026-12-02 19:51:42.218 INFO  [game] peer's TIRO 14 never arrived; the peer resends it
2026-12-02 19:51:42.218 INFO  [game] resuming in VezDoOutro
```

```plaintext
2026-12-02 19:51:49.328 INFO  [game] shot 15 at B1: AGUA
2026-12-02 19:52:14.050 INFO  [battleship_net::reader] reader stopped: read error: Connection timed out (os error 110)
2026-12-02 19:52:14.051 WARN  [battleship_net::session] session: connection #3 closed: read error: Connection timed out (os error 110)
2026-12-02 19:52:14.051 DEBUG [game] input: ConnectionLost
2026-12-02 19:52:14.051 WARN  [game] connection lost in VezDoOutro (my_seq 15, peer_seq 14), pausing
2026-12-02 19:52:14.051 WARN  [battleship_net::session] session: reconnecting, giving up in 30s
2026-12-02 19:52:38.061 INFO  [battleship_net::connection] accepted connection from 10.209.17.193:65460
2026-12-02 19:52:38.062 INFO  [battleship_net::session] session: connection #5 to 10.209.17.193:65460 attached
2026-12-02 19:52:38.062 DEBUG [game] input: Reconnected
2026-12-02 19:52:38.062 INFO  [game] reconnected, sending RETOMAR
2026-12-02 19:52:38.062 INFO  [wire] SEND RETOMAR 15 14
2026-12-02 19:52:38.062 INFO  [wire] RECV RETOMAR 15 15
2026-12-02 19:52:38.063 DEBUG [game] input: Received(Retomar { last_sent: 15, last_received: 15 })
2026-12-02 19:52:38.063 INFO  [game] peer RETOMAR 15 15; mine: my_seq 15, peer_seq 14
2026-12-02 19:52:38.063 INFO  [game] peer's TIRO 15 never arrived; the peer resends it
2026-12-02 19:52:38.063 INFO  [game] resuming in VezDoOutro
```

## Testes automatizados de operações no socket

Testes automatizados do teste obrigatório (duas mensagens seguidas e uma mensagem partida):

| Teste                                                       | Arquivo                                  | O que verifica                                    |
| ----------------------------------------------------------- | ---------------------------------------- | ------------------------------------------------- |
| `two_messages_in_one_chunk`                                 | `crates/battleship-net/src/framing.rs`   | Duas mensagens chegando em um único `recv`        |
| `one_message_split_across_two_chunks`                       | `crates/battleship-net/src/framing.rs`   | Uma mensagem chegando partida em dois `recv`      |
| `over_tcp_lines_arrive_and_writer_shutdown_ends_the_thread` | `crates/battleship-net/src/reader.rs`    | Mensagem partida e duas seguidas sobre TCP real   |

### Execução de todos os testes automatizados

```plaintext
    Finished `test` profile [unoptimized + debuginfo] target(s) in 0.27s
     Running unittests src/lib.rs (target/debug/deps/battleship_core-72ff99ae28a4e4b3)

running 131 tests
test board::tests::hit_then_sink ... ok
test board::tests::miss_is_agua ... ok
test board::tests::last_ship_sunk_is_fim ... ok
test board::tests::own_view_shows_ships_and_water ... ok
test board::tests::repeated_square_is_refused_and_not_counted ... ok
test board::tests::sinking_a_ship_does_not_depend_on_shot_order ... ok
test board::tests::target_detects_fim ... ok
test board::tests::target_records_results ... ok
test board::tests::target_refuses_a_second_result_for_a_square ... ok
test board::tests::view_is_a_snapshot ... ok
test board::tests::touching_ships_are_separate ... ok
test coord::tests::accessors_use_wire_values ... ok
test coord::tests::error_messages_are_readable ... ok
test coord::tests::new_rejects_off_board_indices ... ok
test coord::tests::every_square_round_trips ... ok
test coord::tests::orders_row_by_row ... ok
test coord::tests::parses_corners_and_edges ... ok
test coord::tests::rejects_bad_rows ... ok
test coord::tests::rejects_empty ... ok
test coord::tests::rejects_malformed_columns ... ok
test coord::tests::rejects_out_of_range_columns ... ok
test fleet::tests::bad_ship_text_is_rejected ... ok
test fleet::tests::cells_follow_orientation ... ok
test fleet::tests::builder_tracks_progress_and_undo ... ok
test fleet::tests::check_does_not_modify_the_builder ... ok
test fleet::tests::error_messages_are_readable ... ok
test fleet::tests::incomplete_fleet_lists_missing_kinds ... ok
test fleet::tests::kinds_have_spec_lengths_and_counts ... ok
test fleet::tests::overlap_is_rejected_with_the_shared_square ... ok
test fleet::tests::rotation_flips_orientation ... ok
test fleet::tests::placement_order_does_not_matter ... ok
test fleet::tests::same_start_square_overlaps ... ok
test fleet::tests::ships_may_not_leave_the_grid ... ok
test fleet::tests::ship_text_round_trips ... ok
test fleet::tests::ships_may_reach_the_edges ... ok
test fleet::tests::too_many_of_a_kind_is_rejected ... ok
test fleet::tests::valid_fleet_is_accepted ... ok
test board::tests::full_game_on_both_boards_agrees ... ok
test game::tests::connected_sends_ola_with_nickname ... ok
test game::tests::connection_lost_before_the_game_ends_it ... ok
test game::tests::connection_lost_pauses_and_remembers_the_phase ... ok
test game::tests::drop_before_the_resultado_arrived ... ok
test game::tests::drop_before_the_tiro_arrived ... ok
test game::tests::early_frota_only_while_waiting_for_the_final_resultado ... ok
test game::tests::drop_with_nothing_pending ... ok
test game::tests::ending_the_game_cancels_the_pending_timer ... ok
test game::tests::fim_received_moves_to_fim ... ok
test game::tests::fim_received_reveals_my_fleet_and_waits ... ok
test game::tests::fleet_placed_during_handshake_waits_for_ola ... ok
test game::tests::five_unanswered_resends_lose_the_connection_and_keep_the_tiro ... ok
test game::tests::frota_before_the_end_gets_erro_turno ... ok
test game::tests::fim_sent_moves_to_fim_and_repeats_are_still_answered ... ok
test game::tests::full_handshake_between_two_games ... ok
test game::tests::guest_starts_in_vez_do_outro_when_it_is_ready_last ... ok
test game::tests::drop_at_the_end_still_finishes_the_game ... ok
test game::tests::host_sends_retomar_only_once_per_reconnection ... ok
test game::tests::guest_with_a_pending_tiro_resends_after_its_retomar ... ok
test game::tests::host_starts_in_minha_vez_when_peer_is_ready_last ... ok
test game::tests::incoming_tiro_is_answered_from_the_own_board ... ok
test game::tests::invalid_frota_is_reported_even_when_the_answers_match ... ok
test game::tests::malformed_and_out_of_place_messages_in_game ... ok
test game::tests::malformed_line_gets_erro_invalida ... ok
test game::tests::messages_out_of_order_get_erro_turno ... ok
test game::tests::new_seq_at_a_square_already_shot_gets_erro_repetida ... ok
test game::tests::new_tiro_out_of_turn_gets_erro_turno ... ok
test game::tests::nothing_happens_after_the_game_is_over ... ok
test game::tests::old_seq_without_an_answer_gets_erro_invalida ... ok
test game::tests::peer_erro_in_game_changes_nothing ... ok
test game::tests::peer_erro_is_shown_but_changes_nothing ... ok
test game::tests::full_game_reports_a_cheating_peer ... ok
test game::tests::peer_ola_before_connected_still_gets_our_ola_first ... ok
test game::tests::peer_frota_is_verified_then_tchau_and_close ... ok
test game::tests::peer_tchau_closes_without_answering ... ok
test game::tests::peer_ola_moves_to_placement ... ok
test game::tests::place_fleet_sends_pronto_and_waits_for_peer ... ok
test game::tests::quit_says_tchau_and_closes ... ok
test game::tests::quit_in_fim_says_tchau ... ok
test game::tests::repeated_seq_gets_the_cached_answer_and_is_not_applied_twice ... ok
test game::tests::repeated_seq_with_another_square_still_gets_the_cached_answer ... ok
test game::tests::resends_are_counted_per_shot ... ok
test game::tests::resultado_records_the_answer_and_passes_the_turn ... ok
test game::tests::retomar_and_reconnected_outside_a_pause ... ok
test game::tests::seq_gap_is_accepted_with_a_warning ... ok
test game::tests::reconnect_failed_abandons_a_paused_game ... ok
test game::tests::second_place_fleet_is_ignored ... ok
test game::tests::seqs_count_up_from_one ... ok
test game::tests::shooting_out_of_turn_is_refused_locally ... ok
test game::tests::shooting_the_same_square_twice_is_refused_locally ... ok
test game::tests::shoot_sends_tiro_and_waits ... ok
test game::tests::stale_timeouts_are_ignored ... ok
test game::tests::stale_resultado_is_logged_and_ignored ... ok
test game::tests::tiro_arms_and_resultado_cancels_the_timer ... ok
test game::tests::view_reflects_the_game ... ok
test game::tests::single_timeout_resends_the_same_tiro ... ok
test protocol::tests::formats_every_message_exactly ... ok
test game::tests::the_view_keeps_the_revealed_fleet ... ok
test game::tests::tchau_is_handled_in_every_phase ... ok
test game::tests::full_game_from_start_to_finish ... ok
test game::tests::wrong_version_is_rejected_and_closed ... ok
test game::tests::tchau_in_fim_before_frota_ends_the_game ... ok
test game::tests::while_paused ... ok
test protocol::tests::frota_with_an_incomplete_fleet_still_parses ... ok
test protocol::tests::fim_is_only_detected_on_afundou_fim ... ok
test protocol::tests::rejects_bad_frota_entries ... ok
test protocol::tests::error_messages_are_readable ... ok
test protocol::tests::rejects_bad_results ... ok
test protocol::tests::rejects_control_characters ... ok
test protocol::tests::rejects_bad_numbers ... ok
test protocol::tests::rejects_empty_and_spacing_errors ... ok
test protocol::tests::parses_every_message ... ok
test protocol::tests::rejects_bad_coordinates ... ok
test protocol::tests::rejects_unknown_and_lowercase_commands ... ok
test protocol::tests::rejects_wrong_field_counts ... ok
test protocol::tests::round_trips_every_message ... ok
test protocol::tests::spec_example_conversation_parses ... ok
test protocol::tests::text_field_validation ... ok
test protocol::tests::to_line_adds_the_terminator ... ok
test role::tests::display_is_lowercase ... ok
test verify::tests::acertou_when_it_sank ... ok
test verify::tests::afundou_too_early ... ok
test verify::tests::agua_on_a_ship ... ok
test verify::tests::fim_too_early ... ok
test verify::tests::hit_on_water ... ok
test verify::tests::honest_partial_game_has_no_discrepancies ... ok
test verify::tests::invalid_fleet_is_reported_and_answers_still_checked ... ok
test verify::tests::honest_full_game_has_no_discrepancies ... ok
test verify::tests::overlapping_fleet_is_reported ... ok
test verify::tests::moved_ship_is_caught ... ok
test verify::tests::missing_fim_on_the_last_ship ... ok
test verify::tests::sunk_the_wrong_kind ... ok
test verify::tests::shot_order_in_the_list_does_not_matter ... ok

test result: ok. 131 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running unittests src/lib.rs (target/debug/deps/battleship_net-a7db121719e8f1a6)

running 45 tests
test connection::tests::connect_to_closed_port_fails ... ok
test framing::tests::byte_by_byte ... ok
test framing::tests::completes_a_line_and_keeps_the_rest ... ok
test connection::tests::streams_have_keepalive_and_nodelay ... ok
test framing::tests::invalid_utf8_is_malformed_and_next_line_is_fine ... ok
test framing::tests::line_at_the_cap_is_accepted ... ok
test framing::tests::line_one_byte_over_the_cap_is_malformed ... ok
test connection::tests::same_listener_accepts_a_reconnect ... ok
test framing::tests::multibyte_character_split_across_chunks ... ok
test framing::tests::one_message_split_across_two_chunks ... ok
test framing::tests::oversized_line_is_reported_once_then_resyncs_at_next_newline ... ok
test framing::tests::strips_only_one_trailing_cr ... ok
test framing::tests::too_long_preview_is_truncated ... ok
test framing::tests::two_messages_in_one_chunk ... ok
test logging::tests::default_path_uses_role ... ok
test logging::tests::override_wins ... ok
test reader::tests::forwards_malformed_lines_and_keeps_going ... ok
test logging::tests::writes_timestamped_lines_and_appends ... ok
test reader::tests::frames_chunks_into_lines_then_reports_eof ... ok
test reader::tests::over_tcp_peer_close_is_reported ... ok
test reader::tests::over_tcp_lines_arrive_and_writer_shutdown_ends_the_thread ... ok
test reader::tests::stops_when_the_receiver_is_dropped ... ok
test reader::tests::wraps_events_for_a_shared_channel ... ok
test reader::tests::retries_interrupted_reads_and_reports_errors ... ok
test session::tests::guest_session_connects_and_says_ola ... ok
test session::tests::malformed_and_unparsable_lines_get_erro_invalida ... ok
test connection::tests::host_and_guest_exchange_lines_both_ways ... ok
test connection::tests::writer_shutdown_wakes_blocked_reader ... ok
test wire::tests::drops_terminator_and_escapes_control_chars ... ok
test wire::tests::tags_direction ... ok
test session::tests::host_replaces_a_half_open_connection ... ok
test session::tests::host_turns_away_connections_before_the_game ... ok
test session::tests::host_resumes_when_the_guest_reconnects ... ok
test connection::tests::accept_timeout_returns_none_when_nobody_connects ... ok
test session::tests::dropping_the_ui_quits ... ok
test session::tests::full_game_against_a_scripted_peer ... ok
test session::tests::peer_disconnect_before_the_game_ends_the_session ... ok
test session::tests::quit_says_tchau_and_closes_gracefully ... ok
test session::tests::handshake_placement_and_a_shot ... ok
test session::tests::quit_while_reconnecting_ends_the_session ... ok
test session::tests::unanswered_tiro_is_resent_when_the_timer_expires ... ok
test session::tests::host_abandons_the_game_when_nobody_comes_back ... ok
test session::tests::guest_abandons_the_game_when_the_host_stays_away ... ok
test session::tests::guest_retries_until_the_host_listens_again ... ok
test session::tests::five_unanswered_resends_drop_the_connection ... ok

test result: ok. 45 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.81s

     Running unittests src/main.rs (target/debug/deps/battleship_ui-dcffe396faebd894)

running 100 tests
test cli::tests::cli_definition_is_consistent ... ok
test cli::tests::guest_arguments_with_log ... ok
test cli::tests::at_most_one_mode_and_none_means_the_menu ... ok
test cli::tests::full_error_text_has_usage_and_hint ... ok
test cli::tests::host_arguments ... ok
test cli::tests::a_mode_needs_a_nickname ... ok
test cli::tests::conectar_needs_both_ip_and_port ... ok
test cli::tests::missing_value_is_reported ... ok
test cli::tests::ipv6_and_host_names_are_accepted ... ok
test cli::tests::repeated_option_is_reported ... ok
test cli::tests::unknown_arguments_are_rejected ... ok
test ui::app::tests::a_square_already_shot_is_rejected_locally ... ok
test ui::app::tests::after_the_game_ends_any_key_exits ... ok
test cli::tests::help_is_in_portuguese_and_mentions_every_option ... ok
test ui::app::tests::a_complete_fleet_can_be_undone_before_confirming ... ok
test ui::app::tests::arrows_move_the_cursor_and_enter_shoots_there ... ok
test ui::app::tests::arrows_move_the_placement_not_the_target_cursor ... ok
test ui::app::tests::input_is_capped ... ok
test cli::tests::nickname_is_required_and_validated ... ok
test ui::app::tests::esc_or_ctrl_c_quits_once_and_exits_when_the_session_is_done ... ok
test ui::app::tests::backspace_deletes_typing_first_then_undoes ... ok
test ui::app::tests::key_releases_are_ignored ... ok
test ui::app::tests::invalid_positions_are_refused_with_the_reason ... ok
test ui::app::tests::invalid_squares_are_rejected_locally ... ok
test ui::app::tests::placement_starts_with_instructions ... ok
test ui::app::tests::session_events_update_the_state ... ok
test ui::app::tests::placing_with_the_cursor_and_rotation ... ok
test ui::app::tests::the_cursor_stops_at_the_edges ... ok
test ui::app::tests::r_is_typed_when_the_input_is_not_empty ... ok
test ui::app::tests::shooting_out_of_turn_is_rejected_locally ... ok
test ui::app::tests::the_result_shows_as_soon_as_it_arrives ... ok
test cli::tests::ports_are_validated ... ok
test ui::app::tests::typing_editing_and_submitting ... ok
test ui::app::tests::typed_square_is_shot_in_any_case_and_spacing ... ok
test ui::board::tests::legends_fit_inside_a_pane ... ok
test ui::board::tests::cursor_square_is_highlighted ... ok
test cli::tests::unresolvable_host_is_a_usage_error ... ok
test ui::app::tests::whole_fleet_by_typing_then_confirm ... ok
test ui::board::tests::labels_and_size ... ok
test ui::board::tests::own_board_shows_ships_hits_sinks_and_misses ... ok
test ui::board::tests::revealed_fleet_and_mismatches_are_drawn ... ok
test ui::board::tests::target_board_shows_answers_and_the_pending_shot ... ok
test ui::draw::tests::a_long_mismatch_list_is_cut_to_fit ... ok
test ui::board::tests::unplaced_fleet_is_open_water ... ok
test ui::draw::tests::overlay_text_wraps_by_words ... ok
test ui::draw::tests::ship_counts_read_well ... ok
test ui::draw::tests::paused_status_shows_the_time_left ... ok
test ui::draw::tests::the_countdown_rounds_up ... ok
test ui::app::tests::log_lines_have_a_timestamp_and_are_bounded ... ok
test ui::draw::tests::game_over_status ... ok
test ui::draw::tests::boards_are_drawn_with_labels_and_counts ... ok
test ui::draw::tests::no_banner_when_not_paused ... ok
test ui::draw::tests::end_screen_reports_a_consistent_fleet ... ok
test ui::draw::tests::layout_has_boards_status_log_and_input ... ok
test ui::draw::tests::end_screen_shows_the_revealed_fleet_on_the_target_board ... ok
test ui::draw::tests::end_screen_lists_the_mismatches ... ok
test ui::menu::tests::address_forms ... ok
test ui::menu::tests::esc_quits_while_choosing_and_cancels_while_waiting ... ok
test ui::menu::tests::host_is_chosen_with_the_arrows ... ok
test ui::menu::tests::empty_or_bad_addresses_show_a_message ... ok
test ui::menu::tests::the_art_is_the_expected_size ... ok
test ui::menu::tests::connecting_to_nobody_fails_with_a_message ... ok
test ui::menu::tests::a_failure_returns_to_the_choice ... ok
test ui::menu::tests::small_terminals_show_only_the_menu ... ok
test ui::draw::tests::pane_titles_use_the_nicknames ... ok
test ui::menu::tests::the_nickname_follows_the_apelido_rules ... ok
test ui::menu::tests::the_nickname_is_capped ... ok
test ui::menu::tests::the_nickname_is_required_before_starting ... ok
test ui::draw::tests::complete_fleet_asks_for_confirmation ... ok
test ui::menu::tests::typing_an_address_and_connecting ... ok
test ui::draw::tests::end_screen_names_the_winner_and_the_loser ... ok
test ui::menu::tests::the_menu_shows_both_buttons_and_the_field ... ok
test ui::draw::tests::the_log_shows_the_newest_lines ... ok
test ui::menu::tests::the_cursor_sits_in_the_selected_field ... ok
test ui::menu::tests::without_a_nickname_the_cursor_starts_on_the_name ... ok
test ui::placement::tests::confirm_needs_a_complete_fleet ... ok
test ui::placement::tests::invalid_place_changes_nothing_but_the_cursor ... ok
test ui::placement::tests::preview_follows_the_cursor_and_rotation ... ok
test ui::placement::tests::typed_positions ... ok
test ui::placement::tests::ships_come_in_the_fixed_order ... ok
test ui::placement::tests::preview_is_invalid_off_the_board_and_on_overlap ... ok
test ui::placement::tests::undo_takes_back_the_last_ship ... ok
test ui::text::tests::discrepancies_read_in_portuguese ... ok
test ui::text::tests::every_close_reason_has_text ... ok
test ui::text::tests::events_read_in_portuguese ... ok
test ui::text::tests::peer_errors_name_the_code_and_explain_it ... ok
test ui::text::tests::placement_errors_read_in_portuguese ... ok
test ui::menu::tests::the_cursor_follows_the_box_when_the_art_is_shown ... ok
test ui::draw::tests::status_names_the_opponent_and_the_pending_shot ... ok
test ui::menu::tests::tall_terminals_show_the_art_above_the_menu ... ok
test ui::draw::tests::pause_banner_shows_over_the_boards_with_the_time_left ... ok
test ui::menu::tests::the_name_field_is_drawn ... ok
test ui::menu::tests::waiting_is_shown ... ok
test ui::draw::tests::abandoned_game_shows_a_final_message ... ok
test ui::menu::tests::waves_are_blue ... ok
test ui::menu::tests::wide_terminals_show_the_art_beside_the_menu ... ok
test ui::draw::tests::the_cursor_shows_on_the_target_board_only_on_my_turn ... ok
test ui::draw::tests::placed_ships_and_progress_are_shown ... ok
test ui::draw::tests::the_preview_is_green_when_valid_and_red_when_not ... ok
test ui::menu::tests::hosting_accepts_a_connection_in_the_background ... ok

test result: ok. 100 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.08s

   Doc-tests battleship_core

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests battleship_net

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```
