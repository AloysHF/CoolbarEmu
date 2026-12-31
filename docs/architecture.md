# Architecture

## Naming and Save States

CoolbarEmu (formerly NicaiEmu) uses the `coolbaremu` command, crates and
libretro core identifiers. Save states use the `CBARSTAT` signature. Previous
project names, save-state signatures and configuration keys are not supported.

## Crate Structure

```
crates/
├── coolbaremu-core/         # Platform-independent emulator engine (library)
│   └── src/
│       ├── lib.rs            # Crate root and public re-exports
│       ├── cbe/              # CBE container parsing
│       │   ├── mod.rs        # Archive and resource-type definitions
│       │   ├── archive.rs    # Section/resource scanning and loading
│       │   ├── sce.rs        # Scene resource decoder
│       │   ├── map.rs        # Map resource decoder
│       │   ├── actor.rs      # Actor resource decoder
│       │   └── resource.rs   # Resource entry helpers
│       ├── machine/          # Guest machine (CoolbarMachine)
│       │   ├── mod.rs        # Executable parsing, boot, frame loop, input
│       │   ├── memory.rs     # Sparse guest memory regions
│       │   ├── packages.rs   # Guest resource package parsing
│       │   ├── virtual_fs.rs # Sandboxed guest filesystem
│       │   ├── cpu_bridge.rs # Execution loop and service dispatch
│       │   ├── drawing.rs    # Framebuffer drawing, blits, and text
│       │   └── services/     # Firmware service handlers by manager
│       ├── audio_engine.rs   # WAV/MP3/MIDI decoding and mixing
│       ├── image_decoder.rs  # CBE GIF and firmware PNG decoding
│       ├── save_state.rs     # Versioned, checksummed save-state codec
│       └── runtime.rs        # Scene-level HLE (crate-internal, experimental)
├── coolbaremu/              # Standalone binary (→ coolbaremu)
│   └── src/
│       ├── main.rs           # Window loop, CLI, input, audio output
│       └── standalone/       # Display scalers, key/gamepad mappers, window backend
├── coolbaremu-tools/        # Archive analysis and headless diagnostics
│   └── src/
│       ├── bin/
│       │   ├── cbe_boot.rs   # Headless boot tool
│       │   ├── cbe_analyze.rs # Archive analysis tool
│       │   └── cbe_disasm.rs # ARM/Thumb disassembly tool
└── coolbaremu-libretro/     # Libretro cdylib/staticlib (→ coolbaremu_libretro.{dll,so,dylib}, .a for wasm)
    ├── coolbaremu_libretro.info   # RetroArch core metadata
    └── src/
        ├── lib.rs               # crate root
        └── libretro/
            ├── api.rs           # Exported libretro functions
            ├── callbacks.rs     # Callback management
            ├── constants.rs     # libretro constants
            ├── logger.rs        # Bridges the `log` crate to the frontend
            └── types.rs         # libretro type definitions
```

Ordinary offline HTTP GET uses `(url, callback, handle_out)`: the third argument receives
a unique request handle. The deferred callback receives `(0, 0, 0, 9)` rather than
a fabricated application data packet. GET errors reach active screens as well as
screenless callers. Raw channel attempts deliver `(0, 0, 0, 6)` with a false
synchronous result instead of claiming a live connection. `SendData` takes the
channel handle, length and payload pointer in that order and returns false
offline; it retains bounded diagnostic bytes without fabricating server data.
HTTP POST uses `(url, length, body, callback, handle_out)` and delivers the same
offline error after its three-tick queue delay, including to loading screens.
Servers are assumed unavailable: timer callbacks registered during channel/POST error
delivery, or by the waiting screen immediately afterward, are remembered as
offline continuations. Only the first subsequent timer can consume that screen
association. New timers using those same
callbacks on loader screens in the original executable's data image expire on
the next timer dispatch, including subsequent update stages
scheduled by screen logic. Other timer callbacks, existing timers and GET
error handling retain their requested delays; the guest clock keeps
its normal pace. Heap-owned embedded application screens keep normal timeouts
even when they reuse the loader's network wrappers. The error-delivery scope resets even on callback failure.
The callback registry is transient and adds no serialized state fields.
An accepted request is not a completed update: suppressing that callback leaves
embedded applications waiting at their startup prompt.

The legacy payment service has a local consumption backend for its version 4.2
`/vm/cl` endpoint on the recognized service hosts. Only validated `consume`
requests use the consumption backend. Supported login probes have a separate
offline response. The consumption receipt contains an
accepted/completed result, no nested payment data, byte-length-prefixed GBK text,
zero remote wallet/ticket balances and one local consumption. Delivery uses a
data callback `(payload, length, length, 0)` followed by completion `(0, 0, 0, 1)`.
When receipt data replaces the matching payment-wait overlay, the core sends
Right Soft directly to the receipt's logic before repaint. The guest module
then returns through its own screen callbacks. This path leaves the frontend's
key state and input queue intact. The simulation runs entirely locally.

An empty registered resource package is populated from the already parsed main
archive when a known resource is requested. Both guest package tables and host
resource data are initialized, so embedded programs can resolve images through
their own package methods. Registered child packages are resolved by the existing
named-package loader. Fixed-manager image-stream decoding also accepts the alternate LCD
slot 50 when the caller supplies a mapped output image header.

Fixed-manager input factories 11 and 12 create password and account controls.
Their state and private registry live in guest memory so snapshots preserve
focus and text without a codec layout change. Controls accept numeric keys,
mask password pixels, notify guest edit callbacks and fill bounded text records
containing a length and caller-owned buffer pointer. Painting is restricted to
their owning active screen. Basic modal popups support confirmation, cancel,
release and deferred button results. General text input, full input-method
dialogs and account authentication are not implemented. Firmware popup messages
can still be missing, and the XiaoKu client has no usable content pages offline.

Native dispatch 0xaf consumes a pointer to one allocation-size word and returns
a scalar request handle. Fetch 0x7d1 writes the allocated pointer to the supplied
output slot. It must not apply the generic object frame+8 writeback to this
one-word argument: that address can hold a guest return address. Scalar allocation
and file results share a transient request-result cache.

GameOld Random returns signed values in the inclusive requested range using the
existing deterministic generator. Fixed-manager callers use the advancing guest
clock. OldLib_064 rectangle text reads dimensions/color from the stack, wraps GBK
glyphs and returns packed line count/text width without overwriting source text.

Native dispatch file operations marshal a three-word argument record. Requests
0x41a (open), 0x41b (write), 0x427 (read) and 0x42a (size) return a request identifier;
the subsequent 0x7d1 request retrieves the most recent scalar for that identifier.
Close (0x41c) returns its status directly. Paths use the guest filesystem's
byte-order-aware decoder, while mode strings remain byte strings. Handle zero is
valid, EOF returns the number of bytes actually read, and invalid operations
return 0xffffffff. The files remain in memory and are not persisted to the host.

Resource-package lookup recognizes the exact extended file-package marker
(`1` at offset 84). Compact in-memory descriptors can place unrelated pointer
storage at that offset; treating every nonzero byte as a file marker incorrectly
routes resident resources through file I/O and prevents dynamic code loading.

Native global-block requests (0x8e), including their marshalled fetch form,
return the shared memory-block descriptor and its allocation/reset/release
methods. Fetching the v3 GameManager also switches image headers to 32-bit
dimensions. Its compact resource-package descriptor occupies 76 bytes; extended
file fields and methods must not overwrite the following guest object.

Old-lib blits and digit drawing read arguments beyond r3 from the guest stack.
Window updates call registered guest logic, and repaint callbacks share the dirty
rectangle with old-lib drawing. Left/top clipping advances source coordinates;
picture-library fills also honor the dirty rectangle.

The offline billing manager returns a simulated purchase count for
`GetPayNumByAppId` (group 12, index 0). Method 1 retains a count of one for
the account login flow. Other methods return zero. In particular, guests
use a zero count for method 3 to start a local trial without opening a
renewal dialog. Remaining days are queried separately.

The v3 billing entries retain the address differences used by guest wrappers:
remaining-days is 3764 bytes after pay-count, and the SMS entry is another 1376
bytes later. These entries use existing offline billing semantics and defer the
local SMS result callback from the sixth argument. No external SMS is sent.
The fixed-manager SMS entry accepts its existing app ID 14 and reads the callback
from the seventh argument. Accepted requests defer the same local success value
(`1`) as the native entry; rejected requests do not queue a callback, and cancel
removes pending SMS results.

The legacy GameManagerOld text-box constructor (index 71) uses the same bounded
initializer as the direct text-box method path. Its methods end at offset
0x34; applying the generic 0x100-byte constructor filler corrupts neighboring
screen state even when the constructor itself returns without an error.

Legacy picture-library methods maintain a bounded image-index table and resource
ID cache, decode images through the shared stream decoder, and draw through the
RGB565 blitter. The constructor stores its scanline at offset 0, target at 4,
capacity at 8, ID/image arrays at 12/16, count at 20, and release marker at 22.
Release frees the owned allocations and clears these fields; unknown image
indices and exhausted capacities do not allocate fallback objects.
The picture-library number method at `+0x44` draws signed decimal glyphs from a
selected image to the library's current target. Its stacked arguments provide
cell height, position and alignment; zero, negative values and clipped output
use the same transparent blitter as the library's other drawing methods.

CoolbarEmu executes native CBE applications instead of replacing their game logic with a scene preview. The core is platform-independent and exposes a framebuffer plus phone-key input to frontends.

## Boot flow

1. `CbeArchive` scans flat, grouped, and nested resource-package sections and records resource names and ranges.
2. `CbeExecutable` validates the executable header, segment bounds, checksums, and guest byte order.
3. `CoolbarMachine` maps code, initialized data, stack, heap, manager tables, and service trampolines into the guest address space.
4. The ARM/Thumb interpreter runs the application initializer and entry point, including interworking branches and compiler-generated PC-relative jump tables.
5. Applications that contain an installer can extract their named resource packages into the sandboxed guest filesystem before launching the installed entry point.
   The network application manager retains entry descriptors and dispatches
   startup callbacks independently of the manager initialization directory.
6. Each 100ms guest tick dispatches logic from the top screen downward until an
   event is consumed, then renders stacked screens from bottom to top.
   Input frames deliver one key or touch event instead of an additional idle
   event, preserving guest-owned input edges until rendering. Registered native
   parsers continue polling input once through their idle callback.


Pending resource callbacks bound to a new screen run before its initialization,
so initialization can use the objects created by resource loading. A screen's
load callback otherwise runs on entry only when initialization requests
resources or the screen has no initializer at all; replaying it beside an
initializer can reset state that initialization has just positioned. Requests
issued during initialization still run before logic and rendering. Screens
registered beneath an overlay also initialize and load their resources. Closing
an overlay resumes the underlying screen without repeating its initialization
or resource loading.

Screens driven through the screen service (group 14) release their resources
when they are replaced: a set-screen call queues the outgoing screen's destroy
callback (slot +4, pairing the initializer at slot +0) on the pending-callback
pump, so it runs before the incoming screen initializes. Re-selecting the
screen that is already current destroys nothing. Without this release a
re-entered screen keeps its previous life's dynamic state alongside the fresh
one, which corrupted games that index level data by position
(B/碰嘭球.CBE, issue #189). Closing a screen with the pop service and the
fixed-manager screen change (game service 60) intentionally perform no
release: pop must keep suspended overlay state intact, and the fixed-manager
ABI keeps screens alive across switches, with a slot +4 that is not a destroy
callback. A fixed-manager guest re-selecting the screen that is already active
through game service 60 is requesting a round restart: the host clears that
screen's initialized flag so its initializer runs again on the next tick,
without releasing the screen or replaying its resource load callback
(B/机场指挥部.CBE, issue #181). An idle corpus scan found no other title
re-selecting its active screen in the first 200 frames.

## Guest memory

The machine uses checked sparse regions rather than reserving the entire 32-bit address space. Guest reads and writes honor the executable's byte order. Initialized data, stack, heap, service-manager state, and framebuffer storage are writable. Unmapped accesses are recorded for diagnostics, and an unmapped instruction fetch stops execution with an error.

Memory-block allocations clear their aligned storage, including storage reused
after a block reset. General heap allocations are also returned zeroed,
including recycled runs, because guests that rebuild scenes from reused buffers
read stale bytes as live object state (issue #121). Resource lookup preserves
mapped resident payload pointers even when bytes beyond a compact package
descriptor resemble a file marker.

## Guest termination

The ARM C runtimes linked into CBE applications terminate through the Angel semihosting interface: ARM `SWI #0x123456` or Thumb `SVC #0xAB` with operation `0x18` (ReportException). The machine treats such an exit as a normal halt: the frame loop stays idle and error-free, and frontends keep presenting the last framebuffer. Semihosting `WRITEC`/`WRITE0` console output is captured under `CBE_TRACE` and is useful for reading guest-side diagnostics such as C runtime arithmetic-exception messages.

## Service bridge

Native applications receive guest-callable tables whose entries lead to emulator trampolines. Implemented service families include:

- heap and memory-block allocation;
- guest file access and directory queries backed by an in-memory sandbox;
- resource lookup by identifier and name, including file-backed data packages;
- byte- and word-length-prefixed stream reads across both DreamFactory manager table layouts;
- RGB565 screen and image drawing;
- GBK text measurement and rendering;
- phone-key edge and held-state queries, with held keys remaining visible on
  every guest tick until the frontend reports their release;
- signed 16-bit arithmetic helpers (`Abs`, `Max`, `Min`) used by the fixed
  GameManagerOld table to accumulate sprite bounding boxes;
- screen transitions and resource notifications;
- a bounded subset of C-style formatted strings.

Stream integers and 32-bit string lengths use little-endian encoding independently
of the guest CPU's byte order. Both stream-manager layouts write 16- and 32-bit
values in that same encoding, preserving adjacent bytes and allowing a big-endian
guest to read back its saved counters without byte-swapping their values.
The cursor stored in guest memory retains native
byte order and advances past the prefix and payload, so a big-endian application
can read the following field without losing its position in an XSE stream.

For supported fixed-manager scenes, the scene loader exposes XSE regions as
guest records containing the center, dimensions, trigger kind, and script
handle. The application checks position and input against those records and
asks the emulator to run the selected script function. The script interpreter
bridges host commands to the guest's registered callbacks, which draw
dialogue through the normal screen rendering path and update quest state.
Scene scripts run their `Init` entry after the guest creates scene entities
so each new scene reads the quest progress held by the application.
Save-state version 4 preserves the interpreter state and loads version 3
snapshots with an empty interpreter.

Scene transitions can reattach a reused panel. The window service keeps an
existing attachment in place, preserving an acyclic sibling chain for the
guest's repaint and invalidation walks.

Both fixed-manager camera slot pairs update the world origin in the scene
header. The viewport retains its screen position and size while the map and
actors scroll together.

Unsupported service entries currently return a neutral value. Service usage counters and opt-in tracing make missing behavior observable during compatibility work.

The shared I/O table and all I/O initializer entry points use the same method
addresses. The first 24 methods have a 0x100-byte spacing because guest startup
code identifies the NV implementation by subtracting adjacent function pointers
and derives its read/write callbacks from method 17. Private tables retain this
layout while each initializer writes only its declared number of slots.

## Rendering

Fixed GameManager image services route to GameLCD: indices 1-3 draw images,
4 draws a decimal number from a glyph strip (the same gameold DrawNumber the
native dispatch reaches at slot 4), 14 sets the clip, 24 returns it, and
32/33 draw opaque/transparent image targets.
Both tables use the same source offsets and clip state.

Native dispatch sid 82 copies the v3 gameold table into the caller's buffer:
the drawing slots (0x00..0x3c) resolve to a dedicated service table (clipped
image blits, full-screen draws, digits, the UI-skin helpers, text, clip
control), the remaining slots to the shared service entries with the v3
8-byte gap folded in, and slots the guest already filled are left alone.
Building that library also switches image headers to the wide layout the
native guests read: u32 width/height at +4/+8 with 16-byte headers, the
screen header included. Every image-header access goes through the same
pair of helpers, so narrow and wide titles share one code path.

Unknown object method slots are assigned the inert object-method kind, never
the global GameManager kind. Object arguments must not trigger global
constructor heuristics that write through caller stack slots. These inert
methods do not establish support for the object's unimplemented behavior.

Fixed-address picture-library services share the legacy picture implementation
for load/cache, image sizes, drawing targets and owned-resource release. The
constructor initializes the default target and ownership marker explicitly.
Screen-target image and number blits also honor the fixed GameLCD clip stored
in the screen descriptor. Guests can draw a complete glyph strip through a
single-cell destination clip; source offsets advance with the clipped destination.
Opaque, alpha and cropped variants share this behavior. Offscreen targets retain
their own image bounds and do not inherit the LCD clip.

Fixed legacy window repaint clips each dirty rectangle, invokes its guest
paint callback synchronously with the configured context, and visits child
and sibling windows. CPU registers are restored after each nested painter;
dirty queues are cleared after drawing. Guest callback errors propagate.

Legacy text boxes retain GBK byte offsets and byte lengths in owned line
tables, expose page counts in the guest object, and render the selected page
with horizontal/vertical alignment and RGB888 colors. Constructors receive
the final geometry arguments on the stack. Drawing respects the configured
line height; releasing a box frees its line tables without freeing guest text.

The guest owns an RGB565 LCD surface managed by the core's `DisplaySurface`.
Startup full-surface clips, rectangle fills, and completed scanline clears
select supported 176×220, 240×320, 240×352, or 240×400 LCD modes, including
landscape variants. Explicit startup clips take precedence over inferred modes.
When those requests are absent, the first three callbacks accumulate background
and tile drawing extents. Glyph cells and narrow vertical strips are excluded;
a supported mode must match the right edge, with at most one 16-pixel text row
left below the artwork. A larger startup backdrop supersedes a smaller splash.
Unresolved geometry falls back to 240×400, and later drawing cannot resize it.
Packed LCD points and rectangle corners follow the guest's byte order across
image placement, clipped blits, fills, outlines, lines, and touch hit tests.

The active width, height, and aligned row stride feed the guest screen header,
image blits, rectangle clipping, panel invalidation, text rendering, screenshot
export, and frontend geometry. The backing allocation retains capacity for a
240×400 surface, and a mode change preserves existing pixels while repacking
rows. Save states retain the active dimensions in the existing guest screen
header, with the hint source retained in its reserved bytes; loading restores
host geometry directly from that header. Presentation rotation is separate
from LCD dimensions:
native landscape surfaces are displayed directly in automatic mode, while
profiled games with pre-rotated artwork use an additional rotation. Explicit
orientation overrides remain available. Pointer coordinates and text use the
same size-aware inverse rotation. The libretro frontend reports geometry after
guest drawing so video dimensions and the submitted pixel buffer agree within
the same frame. The desktop frontend adjusts an automatically sized window
when startup resolves the LCD dimensions, preserving manually resized windows
and fullscreen presentation.

Image resources are reconstructed from the CBE GIF variant or firmware PNG
representation, decoded, and copied into guest image objects. Custom GIF
palettes use big-endian RGB565; firmware PNG palettes use little-endian RGB565
while PNG chunk lengths remain big-endian. Firmware-wrapped PNG images expose
fully transparent pixels as RGB565 zero so guest transforms that copy only pixel
words retain color-key transparency. LCD slots 49 and 50 decode type-1 GIF
streams as kind 1 with a zero color key. The pointer starts at the first
RGB565 pixel of the padded rows, even for a stream in a mapped package.
The host keeps a separate transparency mask for these images. Slot 49 also
accepts an image ID and a package. That form preserves the indexed image
layout. Sprite-sized images using firmware alpha have a UCS-2 codec name
(`coolbar_png`), an RGB565 plane whose rows follow the rounded-up pitch, and one
raw alpha byte per pixel at the offset the blitter derives from that pitch. Both
planes advance by the pitch-width delta per row, so sprites whose width is not a
multiple of four are stored pitch-strided, not tightly packed. Their image kind
selects the blitter's per-pixel blend path, so transparent pixels no longer turn
black when the guest draws a sprite itself, and the decoded 0–255 alpha reaches
the blitter unchanged, letting its 5-bit level table reproduce soft light and
shadow gradients. Larger transparent images keep the
host-side representation: a separate bit-packed transparency mask after the pixel
data in the same allocation, marked with a host tag. Alpha blits consult either
representation and preserve opaque black pixels. Opaque images and full-screen
overlays retain the bit-packed mask, using one bit per pixel instead of one byte,
so titles that keep many images alive stay within the existing 4 MiB general-heap
boundary without overlapping the dedicated memory-block pool. Legacy byte-mask
tags remain readable in otherwise compatible save states. Guest-created images
without this metadata retain zero-color transparency. Both representations are
part of guest-memory save states, so no serialized field layout change is
required.

Image streams may reside in guest static buffers as well as host heap
allocations. Decoding stays within the mapped memory region and, when known,
the remaining allocation boundary. Resource-package initialization writes only
its compact descriptor fields; adjacent objects in the same allocation retain
their image tables and callbacks.

Some custom GIF headers resemble ICO files, so a failed standard-image decode
falls back to the CBE decoder. The desktop frontend converts the completed
screen to 32-bit RGB for `minifb`. Text is decoded as GBK or guest-endian UCS-2 and rasterized from an
embedded Unicode font, so the core does not depend on host fonts. Text
coordinates live in the presented display space: for rotated games the glyphs
are mapped from the presented display back into the active LCD surface pixel
by pixel. `DrawText` honors valid target images and their local coordinates,
including `(0, 0)` in an offscreen glyph cache. Only context-only callers with
no valid image use the pen origin latched from `GetScreenImage`; stale register
values must not redirect cached glyphs to the screen.
String APIs support explicit offscreen images and the raw LCD buffer alias.
`DrawText` reads its RGB565 color from the low 16 bits of the full fifth ABI
argument word. On big-endian guests the leading halfword contains padding,
rather than the color.
Clipped strings honor their pixel width; rectangle strings wrap and return their
occupied line count and width. Scalar and packed LCD line APIs include both
endpoints and clip pixels to the active surface. Scalar outline/fill rectangle
services accept screen coordinates with a stack color; explicit image destinations
retain their separate geometry and color arguments. Missing firmware text returns
a valid empty string; built-in phone UI strings are not supplied.

The stdio `VmGetRand` service advances the existing deterministic 15-bit LCG
stream. It does not return the CPU instruction counter; repeated requests must
vary even without advancing guest instructions, including rejection-sampling
loops that generate a new deck when restarting a game.

## Headless execution

Screen logic and rendering callbacks are optional while firmware dialogs
suspend the underlying screen. Deferred callbacks continue to run and can
restore the screen; frames without rendering preserve existing pixels.

Firmware list controls own a screen, guest-memory item records and selection
state. Their methods preserve guest callback fields, apply image/color skins,
and route directional and soft-key input through deferred guest callbacks.
Nested controls use the same screen stack as application screens; releasing a
control removes its screen and frees its owned memory.

Native game-manager tables bind pointer held/down/up/drag queries, pointer
coordinates and current key state to the shared input state. Sized rectangle
hit tests use their supplied coordinates and exclude the far edge, so idle
frames cannot accidentally activate touch-driven menus.

The fixed game manager routes its string and font queries to the GameLCD renderer.
Font queries return pixel metrics rather than echoing leftover stub addresses.
Legacy GameLCD uses separate register/stack arguments for tile blits and
bounded GBK strings (text, byte length, x, y, RGB888). Its clip rectangle lives
in reserved screen-descriptor bytes and is therefore preserved by memory
snapshots. Clip adjustment advances source coordinates as well as destination
coordinates; transparent blits preserve destination pixels for zero RGB565.

`cbe_boot` loads the same archive and machine used by the desktop frontend. It can schedule phone-key presses at exact frames, run a fixed number of callbacks, print machine diagnostics, and save a screenshot. This is the preferred path for deterministic runtime regression checks.

The desktop screenshot mode preserves the last framebuffer produced before a guest callback error. It only writes a PNG when guest execution has produced a framebuffer with more than one color; blank frames and startup failures are reported without creating a screenshot.

### Native DF interfaces

Native DF constructors are bound in both registered and queried function tables.
Registered screens take over the frame lifecycle after resource loading, and
native idle logic can poll a press edge within the same frame. Record files use
bounded sections with little-endian headers and values. Window callbacks receive
stack-passed contexts and paint queued dirty rectangles. Animation resources load
image references and cumulative frame timing; the actor's last-frame duration
query reports that timing rather than the action's frame count, because guests
use it as the action-finished delay and a hit reaction would otherwise never
clear its stun. Mirrored parts and collision methods remain unsupported.

Native registration stores startup and exit callbacks separately; boot invokes
only startup. Registered screen logic polls key and pointer state once per
frame. The fixed manager's record constructor initializes only the bounded
record object, preserving neighboring resource packages. Its UI-skin helper
reads height and slice size from the AAPCS stack. Native allocation requests
(sid 0xb9) write a cleared heap pointer through the request's output address and
return success in a single status byte.

Native dirty-rectangle requests (0x6b/0x6d/0x6e) initialize an eight-byte pool,
append signed rectangle coordinates through a bounded pointer array and bind an
eight-byte listener. Pool storage comes from the supplied guest memory block.
The guest consumes these rectangles to restore background regions on its next
repaint. The listener callback uses a separate service address outside existing
object-table banks. Fetched GameOld drawing slots use the dedicated old-lib
service bank, preserving the other table bindings.

Native text requests 0x3f8 (bounded GBK width), 0x418 (UCS2 length) and 0x453
(bounded UCS2 width) cache scalar results for the following 0x7d1 fetch.
Request fields remain unchanged; two-byte fetches preserve the adjacent word.
Width uses the standard eight-pixel ASCII / sixteen-pixel full-width metrics.
Unknown object requests retain separate method-table behavior. These scalar
bindings prevent pointer values from reaching text-layout arithmetic; they do
not bypass guest assertions or implement the missing startup interfaces.

Embedded-program loaders use the shared virtual-file seek interface and receive
the resource-section offset with the application path. Resource packages with a
separate file context resolve offsets through bounded file reads rather than
interpreting them as guest pointers. The native old-library table exposes LCD
pixel-buffer access and screen changes through their shared implementations.
Diagnostic format-string callbacks preserve the caller's stack and do not create
objects. Fixed-manager allocation slots use the shared owned heap allocator.

Image-page initialization reads compact or standard resource packages from the
specified guest-memory stream. Image IDs resolve within that selected package
rather than the main archive, preserving each page's own background and skin
assets. Explicit package image creation uses the same resource lookup path.

Native scene initialization loads the first SCE2 background map from its resource
name. Map dimensions, image slots, column-major cells and signed placement are
preserved in guest memory. The scene's leading pair is the camera origin that the
container renderer subtracts from actor coordinates, so it starts at zero; the
map already fills the display and storing the map dimensions there translated
every actor off-screen. The embedded scene window draws the first map's tiles
within its packed viewport, using the real tileset indices and signed placement.
Its add-child method uses the shared window hierarchy. Each full background
repaint invalidates the covered foreground windows, then runs their guest
painters through the shared dirty-rectangle traversal. This preserves child
and sibling overlays across frames; nested painter errors propagate to the
caller after restoring the CPU context.
Horizontal and vertical movement queries return signed distances, checking the
map bounds and the directional edge bits on both source and destination cells.
Both native scene layouts bind the movement pair: offsets +0x678/+0x67c and
+0x680/+0x684 use the same horizontal/vertical query implementations.
The origin pair also serves as the scene window's screen rectangle, so a query
follows the queried point only on an axis whose current origin still lies inside
that axis' `0..=map - viewport` scroll range; a window positioned at a screen
offset keeps its rectangle. Double Dragon V10 places its world window at y=62
below the HUD, and treating that position as a scroll offset moved the world
layer over the HUD and left the band it vacated unrepainted (#96).
The shared game service slot 72 initializes a native tile map into a
caller-provided object: the destination arrives in r0 and the picture library in
r3, the map resource name through the fifth AAPCS argument and the tile capacity
through the sixth. The host parses the named map, registers each tile image in
the caller's library, lays out the column-major cell table and the pixel/tile
dimension fields the guest renderer walks, and fills method slots 0x28..=0xbc
with callable AUTO stubs so later indirect calls stay off NULL even when the map
cannot be loaded. The fill never leaves the caller's allocation or runs into the
following object or shared picture library, whose fields live immediately after
the map object, and it only claims slots that are still zero. Without the handler
the call fell through to the generic constructor path and left every method slot
zero, faulting the guest on its next indirect call.
Tile sizes come from map metadata; malformed or truncated maps are rejected.
For scenes with empty built-in actor tables, the application's trailing-data
callback runs synchronously with the decoded stream and its byte cursor. The
caller CPU is preserved and callback errors propagate through the service bridge.
Additional scene layers, built-in actor tables and complete gameplay remain
unverified.

Native file-name conversion writes bounded GBK text as guest-endian UCS2 and
returns its byte count. Resource-directory slots compare actual names and advance
length-prefixed stream cursors. Native bounded RGB888 text drawing targets the
supplied image, honoring byte length and register/stack coordinates.

Read-only companion-resource lookup prefers an exact relative path, then permits
one leading firmware-root directory to be omitted. It preserves the remaining
path and rejects traversal above the virtual root. Directory queries also see
the indexed companion directories. Restoring a snapshot reattaches the content
directory for read access.

Native standalone and libretro frontends enable an installation export on
fresh boot. Other core callers keep a memory-only filesystem by default.
The exporter matches a complete set of named package entries or flat packages
inside type-10 streams against files written in one guest directory. It checks
length-prefixed payloads against the archive, bounds oversized final entries,
and recognizes XSE streams installed as CBM modules or DSH tables. A small
extensionless installation record written after the assets triggers the check.
The last active screen's destroy callback runs before publication so that
the installer can commit its version. The exporter waits for writable handles
to close and callbacks to finish, then stages files in a new sibling directory
and renames it into place. It skips existing destinations and leaves ordinary
guest writes in memory. An export error does not stop emulation.

The Emscripten build treats the wasm filesystem root as flat and indexes only
its direct files, because EmulatorJS extracts the content and its companion
archive there alongside the runtime's own virtual directories.

Screen registration through `vmAddScreenEx` retains its explicit callback context,
including zero. Initialization, resource loading, logic and rendering share this
context. Removing or registering the screen through the default API clears the
override. Contexts are serialized with the screen stack in version-3 snapshots.

Native opaque and transparent image-blit slots use the shared LCD implementation.
They preserve explicit offscreen targets, register-passed source coordinates,
stack-passed size and destination coordinates, and transparency semantics.

Legacy rectangle interfaces use register coordinates and stack-passed height and
RGB565 color. Native and legacy manager paths share the same LCD painter, including
startup canvas discovery. Packed native Unicode requests render guest-endian UCS2
with their explicit byte length, signed position and RGB565 color.

Fixed-manager screen changes register a zero callback context, preserving the
native load callback's state argument. Fixed window regions occupy 0x40 bytes;
constructors initialize only their six method slots and preserve adjacent owner
fields such as image IDs and picture-library references. Their contexts continue
to use the existing version-3 snapshot layout.

Startup backdrop extents may leave up to 32 pixels for a softkey strip and its
padding when resolving a supported LCD mode. Larger startup drawing still cancels
a smaller candidate; presentation orientation remains independent.
