# Live valley viewer controls: specification

This is the owner-approved specification for the Live valley viewer controls, written against the owner's list of interface principles. Slices 1 to 3 in section 5 are merged; slices 4 and 5 are open (see [the orchestrator handoff](orchestrator-handoff.md)). "v1" below is an earlier draft that is not in the repository. **[ran]** means I drove it in the default valley at 4df92ebe; **[read]** means I took it from `src/viewer/`. The owner excluded **accessibility** (remapping, subtitles, colour-blind modes, motion comfort) and **localization**, so this version neither designs for them nor prepares for them. Building placement as direct manipulation is being built separately and is taken as given.

In short, v1's findings were: verbs sit in id menus (`plot3`), not on the selected building; every edit needs a sidebar Commit; Escape and right-click do nothing [ran]; refusals arrive late, in engine terms, in the bottom-left corner [ran]; the sidebar is a shifting debug readout; destructive buttons have no undo; time and graphics hide behind F-keys; and the camera stops at 72 m [ran].

## 1. Layout, revised

v1 had four always-on surfaces: a top bar, a build bar, a minimap and a card. Against Hick's law and visual hierarchy that is too many. v2 shows **two** strips by default, keeps the scene dominant, and reveals everything else on demand.

| Zone | Default | Revealed by |
|---|---|---|
| **Top strip**, slim, full width | Left: the store's grain, flour and bread. Centre: the clock ("17:00 · Dusk") with Pause/Play and Step. Right: a **compass** (north needle plus a "Home" button) | A second line under it says when the clock is stopped or a value is held. Clicking the clock shows the time with buttons for six hours, the day length and one row for each part of the light and air. Clicking the compass expands it into the **map panel** (terrain, river, roads, building names, camera frame, a "Places" list) |
| **Bottom dock**, left to right | The **build bar**: Road, then building groups. Wall and Gate brought the row past seven, so Production opens a flyout; Homes and Storage hold one building each and stay plain buttons until they hold more | Selecting something slides the **selection card** up from the dock's left end and pushes nothing else. **Overlays** and **View** buttons sit at the dock's right end |
| **Scene** | Hover outline and name tooltip; markers (§3) | Tools draw the ghost, the road line and the reason at the cursor |
| **Toasts**, top-right under the strip | Nothing | Outcomes ("Bakery refitted · Undo") and alerts ("Carrier blocked · Go to"). At most 3, each fading after 6 s unless it is an alert |
| **Tucked away** | — | F4 developer overlay (regions, MiB, ticks, coordinates, Copy supply plan); the Scenario drawer (Deliver/Start work/Restock/Order/Clear) behind a dock button until real orders exist; **World editor** and **Scenes** (owner decisions, §6) |

Visual hierarchy: the scene comes first. Then whatever answers "what is happening": the clock and stock at the top edge, alerts top-right. Then the tools at the bottom edge. Gold is reserved for player-relevant warnings; developer text never appears in player view.

## 2. Interaction rules (they hold in every scene, the Terrace included)

1. **Hover, then select.** Hover draws a thin outline and a tooltip with name, state and stock, so inspecting takes no click. Left-click selects (thick outline plus the card). Clicking empty ground deselects.
2. **One tool at a time.** Its dock button stays lit and the cursor carries the ghost or road line, with a **hint line** at the cursor: "Click to place · R rotate · Shift+R 15° · Esc cancel". **Esc or a right-click without dragging** cancels the tool first and the selection second. Right-drag still pans.
3. **Say no before the click.** A blocked ghost differs in more than colour: it turns hatched with a ✕ glyph and a short reason at the cursor, in player words ("Too steep", "Overlaps the Bakery"). An invalid click does nothing.
4. **The click is the confirmation.** There is no Commit. Shift+click keeps the tool. Roads: double-click or Enter finishes, Backspace removes the last point.
5. **Everything can be undone** with Ctrl+Z or the toast's Undo, so there are no confirmation dialogs. The one exception is an edit that would end the delivery, and it should be made not to.
6. **Every action is a labelled button first.** Hotkeys are accelerators printed on the button face and listed in its tooltip. No player feature lives only behind a function key.
7. **Positions are stable.** Panels overlay the scene at fixed anchors and never push one another.

Target clicks are as in v1: place 2, move 1 drag, refit door 3, vacate 2 (+undo), road N+1, close road 2, stock 0 (hover), pause 1, time of day 2, heatmap 2, Terrace 2. One addition: **find a named building, 2** (compass, then Places entry).

## 3. Principles applied

| Concept | Concrete rule in this viewer | Slice |
|---|---|---|
| Progressive disclosure | By default: scene, top strip, dock. Revealed on hover (tooltip), selection (card, with a **Details** fold for production queue and custody), an active tool (hint and reason), and on demand (map panel, Overlays, View, Scenario, F4). Hidden by default: every developer readout, the valley generator inputs, refit options until Refit is pressed | 1, 3 |
| Information scent | Labels name outcomes: "Close road · leaves open ground", "Vacate · keeps the plot", "Back to settlement" instead of "Return to pass". Refit chips preview the change before it applies. The time button shows the current time, not "F6" | 1, 2 |
| Visual hierarchy | One primary action per surface, filled; the rest outlined. Scene > status > tools. No 11 pt gold capitals as section headings (today's `heading_text`) | 3 |
| Gestalt | *Proximity*: an object's verbs sit on its card; stock sits on the store's tooltip and in the top strip. *Common region*: one frame per card or panel. *Similarity*: verbs, toggles and destructive actions each have their own button style. *Continuity*: the road line runs from the last point to the cursor | 1–3 |
| Fitts's law | Confirm where the eye and pointer already are (the click in the scene), not on a far Commit. Dock buttons at least 40 × 40 pt along the bottom edge; card verbs at least 32 pt high. No small text links as the only target | 1–3 |
| Hick's law | At most 7 choices at any level: dock ≤ 7 (groups beyond), card verbs ≤ 5 with Move first, Overlays ≤ 6. Only two strips by default | 3 |
| Recognition over recall | Player names, never ids. Hotkeys printed on buttons. Places list instead of remembered coordinates. The tool hint always shows its keys | 1, 3, 4 |
| Consistency and standards | Esc/right-click cancel, Ctrl+Z, Del vacates, R rotates, Space pauses, WASD pans, Q/E orbits, scroll zooms at the pointer (Anno, Cities: Skylines). The same rules in the Terrace. One button style per kind of action | 1–4 |
| Mental model | The player thinks in buildings, goods, carriers and roads, not plots, regions, ticks, trials or "commit". Edits are built, not committed. Changing the land doesn't silently end the delivery | 1, 2, 5 |
| Wayfinding | The camera pulls back to the whole valley with a tilt curve and zooms at the pointer. **Home** returns to the settlement. **To find the mill**: zoomed out past ~40 m, every building shows a name pin; or open the compass and click Mill in Places. **The gate**: the same, once the valley has one. **A blocked carrier**: an alert toast with Go to, a ! marker above the carrier, and an edge arrow while it is off screen | 4 |
| Minimap or compass | A compass by default (north needle that rotates with orbit, plus Home), expanding to the map panel. The panel reuses the baked relief image the region grid already draws, with roads, buildings and the camera frame on top. The region grid moves to F4 | 4 |
| Waypoints and markers | World-anchored pins: name pins at distance; a state glyph (⏸ idle, ! short or blocked); the selected object's edge arrow when off screen; the existing closed-road ✕ markers. At most one pin per building, clamped to the safe margin | 4 |
| Contextual prompts | One hint line at the cursor per tool. Hovering a building shows its next useful action (for a short bakery, "Needs flour · Add 1"). No tutorial pop-ups at this stage | 1, 2 |
| Focus states and controller navigation | Distinct hover, selected and keyboard-focus states (outline thickness, not colour alone). Tab order follows the visual order (dock, then card). **Controller: not now** (§4) | 1, 3 |
| Legibility at distance | Body text at least **14 pt** at the default 1160 × 740 window, secondary at least 12 pt, never below. On 4K, scale the UI so body text stays at least ~1.7% of window height: about 36 px at 2160 (18 pt at 200% OS scaling). Text over the scene always sits on the ink plate, as the current captions do. Numbers in a tabular font | 3 |
| Safe area and overscan | HUD anchored inside a **16 pt margin** from every window edge; pins and edge arrows clamp to it. **Overscan: not applicable** (§4) | 3, 4 |
| Accessibility, localization | **Excluded by the owner**; neither designed for nor prepared for | — |

## 4. Build now, keep unblocked, not this stage

**Build now (slices 1–4):** progressive disclosure, information scent, visual hierarchy, Gestalt, Fitts, Hick, recognition, consistency, mental model, contextual prompts, wayfinding, compass and map, markers, legibility, hover, selected and keyboard-focus states, and the 16 pt margin.

**Only needs the code not to block it:**
- **One key-binding table**, for consistency and recognition (not remapping): actions mapped to keys, read by the input code, the button faces, the tooltips and the tool hints. Today about a dozen separate key reads are scattered across viewer files [read], so a key printed on a button can drift from the key that works.
- **Focus order equals layout order.** Build the dock and card from ordinary egui widgets in reading order, not custom-painted hit boxes, so Tab and Enter keep working.
- **One text-style table and one UI scale.** Today there are about 15 literal font sizes [read]; set them once through egui `TextStyle`s and drive the scale with `Context::set_zoom_factor`.

**Not this stage:**
- **Controller navigation.** There is no console or TV target in the design docs, eframe has no gamepad input, and egui's focus moves by Tab order, not by direction. It would need gilrs plus custom directional navigation and a cursor for the 3D scene. Weeks of work for no current player.
- **Overscan and TV title-safe (90%).** This is a desktop window; the 16 pt margin covers the real need.

**What egui makes cheap or expensive here:**
- **Cheap:** UI scaling (one zoom factor), tooltips, the keyboard focus ring, anchored overlay areas for the strips and card, and world-anchored pins and arrows (the painter already projects world points for road overlays and ghosts).
- **Moderate:** icons, which need a texture atlas or icon font; until then the dock buttons carry text labels.
- **Expensive:** controller and directional navigation, and animated slide-ins beyond egui's simple fades (cut them).

## 5. Slices, in order

1. **Act on what you click.** Hover outline and tooltip; the selection card with player names and verbs (Move, Refit, Vacate, roof, Focus); delete the id menus; Esc and right-click cancel, then deselect; roads selectable with Close/Reopen; tool hint line at the cursor; distinct hover, selected and focus states. Agree Move's key and drag with the placement work. *Adds over v1:* the hint line and the focus states.
2. **Say no before the click, and allow undo.** Hatched ✕ ghost with the reason at the cursor for place, move, refit and road points; click or Enter confirms; the road line follows the cursor; Ctrl+Z and toasts with Undo. *Adds:* the blocked look beyond colour, and outcome-named labels.
3. **Two-strip HUD in place of the sidebar.** Top strip (stock, clock, Space and Step), bottom dock (build bar, card slot, Overlays, View, Scenario), developer readouts to F4. Built on the key-binding table, the text-style table (14/12 pt minimum, zoom-factor scaling) and the 16 pt margin. *Adds:* the two-strip limit, the table foundations and the legibility rule.
4. **Find your way around the valley.** Pull back to the whole valley with a tilt curve; zoom at the pointer; compass expanding to the map panel with Places; name pins at distance; state glyphs; edge arrows; alerts with Go to. *Grows from v1:* markers and alerts move here from nowhere.
5. **World editor and Scenes (owner decisions, §6).** Brush under the cursor and before/after; a valley change keeps the delivery; the Terrace follows the same rules.

## 6. For the owner to decide

- **World-editor mode:** take land and river editing out of play into its own mode (Cities: Skylines style). This proposal recommends it, but it is a product call.
- **Scenes menu:** the Terrace has moved from a top-level toggle into a Scenes menu (F9, or View → Scenes), beside the kit comparisons. Built as recommended here; the owner has not ruled on it yet, and it is one menu over one typed `scene` command.

## Where following a principle would make this UI worse

- **Hick's law, read strictly,** would hide the build bar behind a single "Build" menu. That adds a click to the most frequent action. Keep the bar and cap it at 7.
- **Fitts's law, read as "actions at the cursor",** suggests radial menus on the building. That loses stable positions and muscle memory. Confirm at the cursor, but keep verbs on a docked card.
- **An always-open minimap** at 1160 × 740 takes about 10% of the scene for something wanted occasionally. A compass by default, map on demand.
- **Controller navigation and overscan margins now** would cost large focus-driven widgets and a 5% dead border for players this game doesn't have yet.
