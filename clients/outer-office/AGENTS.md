# Outer Office — contributor notes

Outer Office (short name OO) is the AI6 operator app (Flutter desktop and web); Moneypenny
is the AI assistant inside it. It talks only to Universal Exports, AI6's authenticated
public API. Build defines and stored preference keys use the short name (`OO_API`,
`OO_DEMO`, `oo.theme`, `oo.backdrop`); the directory and Dart package keep the long one.
Colours come only from `OoTokens` (`lib/theme/`); icons from the design kit's SVGs through
`OoIcon` (line, small sizes) and `OoDuotone`/`OoTile` (`assets/icons/duotone/`, drawn in the
sentinel colours `#F6D58E`, `#B9832F`, `#2A1C08` that `OoDuotone` swaps for the theme's);
Cinzel (`ooDisplayFamily`) only for the wordmark and section labels. The wallpaper
(`OoBackdrop`, one SVG recoloured from `OoWallpaper`) and the map art (`OoMapBackground`, the Overview page's background only;
files by width in `OoArt`, each within `ooArtBudget`) never sit behind tables,
terminals, Run pages, dialogs, green ink, briefings or the chat, and nothing is plotted
on the hero. Ornament (glows, decorative gradients, art) reads `OoTokens.decorated`, which
high contrast clears; never infer it from colours. Accent edges and glow belong to the
selection and the primary action only. `test/contrast.dart` lists the pairs text is drawn
with and checks each theme's chart series: a new text use on a new background joins that
list. Theme choices go through `OoAppearanceChooser` (`lib/theme/oo_appearance.dart`) and
native windows build their app with `boardThemedApp`.

## Boundaries

- Universal Exports owns Station, Mission, Run and terminal-stream state; the app only presents it.
- Never pass M's ingress credential to this application.
- Do not put attach tokens in URLs, browser storage, logs or UI text.
- Terminal input requires an explicit user-scoped write lease; keep viewing read-only by default.
- A window closing only closes the view. It never stops or resumes the Run.
- Treat API fields as untrusted input and keep terminal bytes separate from lifecycle metadata.
- Moneypenny's views (`lib/assistant/`) are A2UI v1.0 payloads validated against AI6's
  `dev.coqui.ai6/views/1.0` catalog (`lib/assistant/ai6_catalog.dart`) and rendered with
  `a2ui_flutter`'s `A2uiSurface` and the app's own widgets under `material_ui` (never
  `basic_catalog.dart`): never render model-written HTML, run a script or follow an outside
  link; a view the parser refuses is shown as refused with its reason. Proposals run only on
  the operator's Confirm. `test/fixtures/assistant_views.json` is shared with the gateway's
  tests: change both sides together.
- What AI6 knows (memories, tradecraft, rules, contacts) is on the Reports page (`lib/reports/`), by kind and
  topic: `loadReports` reads `global`, the person's own `person:ID`, each Operation and a search per known kind
  (the shipped guides, and what a compartment gives); the gateway decides what a person sees, never the app.
  A save is `POST` or `PUT /v1/reports` from `KnowledgeEditorPage` and names the revision it opened, a forget
  `DELETE`, a proposal is decided by `PUT ./assessment` (`accepted` or `no_action`), a built-in (`built-in.` ID)
  is read only and overridden by filing a `global` Report with its title, and **Download as Markdown** saves
  `GET /v1/reports/{id}/document`. A refusal shows in Universal Exports' own words. There is no memory route:
  Moneypenny's menu opens `/reports?report_kind=memory`.

- `lib/forms/` renders any schema and form and names no kind of record, which
  `test/record_forms_test.dart` checks; what is about the roster is in `lib/roster/`. No field,
  title, default, choice or bound is written in Dart: the app shows what the route sends. A record
  type's change regenerates `assets/record_forms.json` (see `README.md`).

## The shared chat

Moneypenny's chat (`lib/assistant/assistant_panel.dart`, and so every placement and the web pop-out)
and the Run attach view (`lib/charges/attach_view.dart`) draw through `coqui_acp_chat_ui`'s
`ChatTranscript` and `Composer`, pinned by one coqui-acp commit for `coqui_acp`, `coqui_acp_chat` and
`coqui_acp_chat_ui`. Outer Office keeps its own conversation and socket: `lib/assistant/chat_entries.dart`
adapts an `AssistantEntry` to the package's `ChatEntryData` (`OoEntry`, `OoSources`, `OoNote`), and the
kinds that are Outer Office's own (views, proposals, cards, her avatar and Markdown) are one `entry`
renderer in each of the two files. `chat_look.dart` makes the `ChatLook` of each theme from `OoTokens`.
A widget the package provides is not kept here; a gap is a change in coqui-acp.

The app's `Theme` and `Material` are `material_ui`'s, the package's are Flutter's own: `OoChatTheme`
(`chat_look.dart`) wraps the chat in Flutter's theme made from the app's tokens, as `OoFormView` does
for forms. The app must carry `flutterMaterialLocalizations` (a test that pumps the chat does too), and the
composer's field is Flutter's `TextField`, not `material_ui`'s: tests find it as `flutter.TextField`.
The package's Copied note is a Flutter snack bar, which this app has no scaffold for, so none shows.

## Flutter windowing

- Stable Flutter lacks the first-party Desktop Windowing API; use the Flutter `main` commit `tools/sdk/sdk.lock` names, installed as `README.md` describes.
- `env.sh` and `env.ps1` under the SDK prefix set `FLUTTER_WINDOWING`; any other Flutter needs `enable-windowing` before running or building a desktop client.
- The API is experimental and internal in this Flutter revision; keep its use isolated in this package and do not describe it as production-stable.
- Web uses one ordinary Flutter app view. Run details navigate inside that page;
  do not enable Flutter multi-view: a view added to a `window.open`ed window draws but takes
  no typing (measured, `docs/assistant.md` "Her own window on the web"). Moneypenny's web
  pop-out is a second copy of the app at `?oo_window=chat` (`lib/assistant/chat_popout*.dart`),
  tied to the page by a `BroadcastChannel`; both sockets are on one conversation.
- Native desktop windows are a separate, experimental Flutter feature. Opening or closing
  a Run window must not start, resume or stop its Run.
- Every native window (a Run's, Moneypenny's popped-out chat) opens through
  `openAppWindow` (`lib/shell/app_window.dart`). Moneypenny's conversation and layout live
  in one `MoneypennyChat` per sign-in (`lib/assistant/chat_layout.dart`), so every layout
  and window shows the same conversation and only one `AssistantPanel` is mounted at a time.
  Her shortcuts are one `HardwareKeyboard` handler in `ChatShell`, which also serves her
  window. The preview's scripted sample (`lib/assistant/demo_conversation.dart`) is built
  only when `MissionBoard.demo`; keep it that way (`test/demo_conversation_test.dart`).
- Pages lay out by the width they are given (`LayoutBuilder`), never the window's: a docked
  chat takes part of it. The window width decides only the shell (rail, top bar, chat).
- The Windows runner starts `FlutterEngine` without a `FlutterViewController` host. `WindowManager` owns all native views, so do not reintroduce the legacy blank host window alongside the Dart-created windows.
- The live terminal uses Guatiao's Dart wire receiver. A browser with X25519
  shares its Noise link with Moneypenny through `BrowserLinks`; the plain
  routes use `web_socket_channel`. Run `dart run tool/build_guatiao_wasm.dart`
  before a non-demo web build to stage the Guatiao and browser Noise modules.
- Attachment credentials remain in memory and one-use cookies stay out of URLs and UI. A browser app and Universal Exports must share an HTTPS origin; desktop connections require a public HTTPS gateway origin.

## Verification

From this directory, run `dart format --output=none --set-exit-if-changed lib test`, `flutter analyze`, `flutter test`, and build the Windows and Web targets with the documented main SDK.

`lib/issues/linked_issues.dart` holds a Mission's Linked issues section and the issue proposals panel.
Issue text is other people's: show it through `revealInvisible`. An action a person lacks is shown
disabled with what it needs, not hidden. `reasonWords` words a blocked reason everywhere it is shown.

A Mission is shown by its handle (`MissionBoard.handleOf`) and routed and linked by its UID, the
`mission_id` the gateway sends. A route's `mission_id` may be a handle, current or former: the
board matches the current one without case, and the Missions page asks `GET
/v1/missions?mission=` for any other and moves the route to the UID. Renaming is
`lib/shell/mission_rename.dart`. Delete is `lib/shell/mission_delete.dart`: `DeleteMissionButton` on a done, failed, blown or abandoned Mission (with `mission.delete`, `MissionBoard.canDeleteMission`) and `DeleteRunButton` on an ended or lost Run (`run.delete`), each behind a confirmation that names what goes; `MissionBoard.deleteMission` and `deleteRun` send `DELETE` and read the board again, and a refusal shows in the gateway's words.

`lib/sleepers/` is the Sleepers page: `MissionBoard.loadSleepers` reads `GET /v1/user/operations/{op}/sleepers`
for each Operation (All is the default), and `sleeperVerb` posts `authorize`, `revoke`, `disable`, `enable` and `fire`;
a refusal shows in the gateway's own `{"error"}` words. Its verbs show only to who holds `mission.control` there, and
Run now on a standing Sleeper with a Run in flight asks before superseding it. A Mission's Sleeper origin
(`MissionNameLine`) links to its row (`OoLinkTo.sleeper`).

`lib/keys/keys_section.dart` is the Keys section of the account page (`lib/access/person_hub.dart`, `#/profile`): the signed-in
person's API keys through `/v1/user/keys` (`?all=true` for an administrator with `account.manage`).
A new key's secret is shown once in a dialog and held nowhere else; a revoke asks first.

A sign-in lasts while it is used. `MissionBoard` renews the token `renew_before` ahead of its end
when input (a key, pointer or scroll, seen by `OoActivity` at the app root and reported by a
pop-out over its `BroadcastChannel`) came since the last renewal. With none it asks "Stay signed
in?" (`lib/shell/stay_signed_in.dart`), counting down to the answer's `idle_ends_at` (the token's
end when null), and signs out when the countdown ends, keeping the route. Every time comes from
the gateway's `expires_in` and `idle_ends_at` on `ooClock`, never the device clock. A non-null
`ends_at` keeps the old "Your sign-in ends at" strip. A pop-out never asks (`idlePrompts`).
