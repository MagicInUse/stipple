<div align="center">

<img src="assets/stipple.png" width="96" alt="">

# Stipple

**A music visualizer for Windows and Linux that reacts to anything your PC plays.**

[**Download for Windows**](https://github.com/MagicInUse/stipple/releases/latest/download/Stipple-windows.zip) · [**Download for Linux**](https://github.com/MagicInUse/stipple/releases/latest/download/Stipple-linux-x86_64.tar.gz) · free, no account, no install

<sub>by <a href="https://magicapps.dev">MagicApps</a></sub>

![Loops](docs/loops.jpg)

</div>

Put something on in Spotify, a browser, a game or any other program, and Stipple turns it into
moving light. It listens to what your PC is already playing, so there is nothing to connect or set
up. Leave it in a small window, or run it full screen on a spare monitor all day.

## What it looks like

<table>
  <tr>
    <td width="33%" align="center"><img src="docs/equalizer.jpg" alt="Equalizer"><br>Equalizer</td>
    <td width="33%" align="center"><img src="docs/blue-haze.jpg" alt="Blue haze"><br>Blue haze</td>
    <td width="33%" align="center"><img src="docs/bonfire.jpg" alt="Bonfire"><br>Bonfire</td>
  </tr>
  <tr>
    <td width="33%" align="center"><img src="docs/tunnel.jpg" alt="Tunnel"><br>Tunnel</td>
    <td width="33%" align="center"><img src="docs/mirrors.jpg" alt="Mirrors"><br>Mirrors</td>
    <td width="33%" align="center"><img src="docs/whirlpool.jpg" alt="Whirlpool"><br>Whirlpool</td>
  </tr>
  <tr>
    <td width="33%" align="center"><img src="docs/orbits.jpg" alt="Orbits"><br>Orbits</td>
    <td width="33%" align="center"><img src="docs/vines.jpg" alt="Vines"><br>Vines</td>
    <td width="33%" align="center"><img src="docs/fireflies.jpg" alt="Fireflies"><br>Fireflies</td>
  </tr>
  <tr>
    <td width="33%" align="center"><img src="docs/spirograph.jpg" alt="Spirograph"><br>Spirograph</td>
    <td width="33%" align="center"><img src="docs/attractor.jpg" alt="Attractor"><br>Attractor</td>
    <td width="33%" align="center"><img src="docs/waterfall.jpg" alt="Waterfall"><br>Waterfall</td>
  </tr>
  <tr>
    <td width="33%" align="center"><img src="docs/sunflower.jpg" alt="Sunflower"><br>Sunflower</td>
    <td width="33%" align="center"><img src="docs/vectorscope.jpg" alt="Vectorscope"><br>Vectorscope</td>
    <td width="33%" align="center"><img src="docs/epicycles.jpg" alt="Epicycles"><br>Epicycles</td>
  </tr>
</table>

These are pictures straight from the app, playing along to real music, or in the last two rows to its
built-in test track. The one at the top is Loops, and there are 19 scenes in all.

## Get started

### Windows

1. [Download the zip](https://github.com/MagicInUse/stipple/releases/latest/download/Stipple-windows.zip) and unzip it anywhere.
2. Run `Stipple.exe` and play some music.
3. Pick scenes and settings in the menu bar, or right-click the picture.

It needs 64-bit Windows 10 or 11.

Stipple isn't code-signed, so Windows may say it protected your PC the first time you run it. If you
downloaded it from this page, choose **More info**, then **Run anyway**. The download is built from
this source code by [GitHub Actions](.github/workflows/build.yml).

### Linux

1. [Download the archive](https://github.com/MagicInUse/stipple/releases/latest/download/Stipple-linux-x86_64.tar.gz) and unpack it anywhere.
2. Run `./stipple` in the unpacked folder and play some music.
3. Pick scenes and settings in the menu bar, or right-click the picture.

Run `./install.sh` if you want Stipple in your app menu. It only adds files to your home folder, and
`./install.sh --remove` takes them out again.

It needs a 64-bit Intel or AMD PC, a desktop from about 2019 or later (glibc 2.28), PipeWire or
PulseAudio for sound, and a graphics driver with Vulkan or OpenGL. On Wayland it runs through XWayland,
which the common desktops include.

If something is missing, start Stipple from a terminal and it says which package to install. On a slim
system that is often `libxkbcommon-x11` (`libxkbcommon-x11-0` on Ubuntu and Debian).

## Flashing lights

Some scenes, among them Tunnel, Whirlpool and Waveform, can flash quickly with the music. That can trigger
seizures in people with photosensitive epilepsy. Stipple says so when you first open it. More
**Speed** or **Force** under **Customize** makes scenes flash more, and others start to as well.

## Controls

| To do this | Do this |
| --- | --- |
| Change any setting | Menu bar, or right-click the picture |
| Go to the menu bar | Alt, or Alt and the first letter of a menu |
| Go full screen | Double-click, F11, F or Enter (Esc leaves) |
| Change scene | Left or right arrow |
| Jump to a random scene | Space |
| Add the scene to your favorites, or remove it | S |
| Change speed, colors and more | C |
| Get help | F1 |
| Move the window | Drag the picture, or the row with the title |

<div align="center">
<img src="docs/menu-bar.jpg" alt="Stipple's menus in the title row: File, Listen, Scene, View and Help, and the open Scene menu with stars for favorites">
</div>

- **File** starts Stipple when you log in and keeps the display awake.
- **Listen** chooses [what it listens to](#choose-what-it-listens-to).
- **Scene** has all scenes, [your favorites and random play](#favorites-and-random-play).
- **View** has **Customize…**, full screen, the title bar, always on top, the frame rate, the graphics card and brightness.
- **Help** explains all of this without internet, and has updates and **About Stipple**, which shows the version.

On Windows the menus share one row with the title and the window buttons. Drag that row to move the window. On
Linux your desktop draws the title bar, and the menus are below it.

The menu bar fades to black together with the picture. In full screen, without a title bar and in very low
windows it only shows while you move the mouse. To hide it, turn off **View > Menu bar**. Alt or a right-click
still gets you to the menus.

## Favorites and random play

Click the star next to a scene in the **Scene** menu to add it to your favorites, or press S while it is on.
**Scene > Favorites** lists them. They are saved on your PC with your other settings.

**Scene > Random play** changes the scene by itself, on a beat:

- **Random all** picks from all scenes.
- **Random favorites** only picks from your favorites. Space does the same while this is on.
- Below that you choose how often, from every 30 seconds to every 30 minutes.

## Make it yours

<div align="center">
<img src="docs/customize.jpg" alt="The Customize panel, with a color wheel, next to the Spirograph scene">
</div>

Choose **View > Customize…**, or press C. The picture changes while you do, for all scenes at
once. If nothing is playing, Stipple shows a silent preview while the panel is open.

**Motion**

- **Speed** goes from slow motion to fast forward.
- **Distance** is how far shapes and trails travel before they fade.
- **Force** is how hard the music pushes.

**Colors**

- **Original** leaves every scene its own colors.
- **One color** uses shades of a color you pick on the wheel or type as a code such as `#ff8800`.
- **Color wheel** adds colors that go with the one you pick: neighbors, opposites, a triangle, a square and more.
- **Rainbow** uses all of them.
- **Palettes** has 15 ready-made ones. Make your own from any of them, with five colors to move around the wheel.

**Hue** turns the original colors or a palette around the wheel, **Vividness** goes down to black and white,
and **Color speed** sets how fast colors change by themselves. **Reset** brings back the original look and
keeps the palettes you made.

## Choose what it listens to

Open **Listen** in the menu bar:

- **Everything you hear** is the default.
- **Everything you hear & say** adds your default microphone, so the picture also moves when you talk. It
  ignores steady background noise. With a Bluetooth headset, using its microphone can make your music sound
  worse. If it does, choose another default microphone in your system's sound settings.
- **Only this app** follows one program and ignores the rest. Start playback first if it isn't
  listed. On Windows this needs Windows 10 version 2004 or later.
- **Output device** stays with one set of speakers or headphones.
- **Microphone or other input** reacts to a microphone or line in.

Stipple never records or saves sound, and it sends nothing about what you play or say anywhere. It only
opens a microphone if you choose one of the entries that use it. The only thing it goes online for is a new
version of itself, and only if you allow it.

## Updates

The first time it opens, Stipple asks how it should update. Until you choose, it stays offline.

- **Full auto:** Stipple looks for a new version on this GitHub page when it starts and then once a day. It
  installs it in the background and restarts by itself, in the same place, once nothing has played for a
  minute. If it's never quiet, it restarts after a day.
- **Semi auto:** the same, but Stipple doesn't restart by itself. You get the new version the next time it
  starts, or right away with **Restart as Stipple …** in the **Help** menu.
- **Manual:** Stipple only looks when you pick **Help > Updates > Check for updates**.
- **No internet:** Stipple never goes online.

You can change your choice under **Help > Updates**. When Stipple looks for a new version, GitHub sees
your internet address, as with any download. If Stipple can't replace itself, for example because it's in a
folder that only an administrator can change, the **Help** menu links to the download instead. Versions before 0.5.0
don't update themselves, so download the current one once.

Every update is signed when it is built, and Stipple ignores anything without the right signature.

## Made to stay on

- On a PC with two graphics cards it uses the power-saving one, unless you pick **High performance** under
  **View > Graphics card**.
- In a small window, Task Manager shows about 50 MB of memory and 15% of one CPU core on a PC with Intel
  Iris Xe graphics.
- It fades to black and stops drawing after a few seconds of silence, and wakes up with the music.
- It pauses while other windows cover it. If you capture Stipple in OBS from behind other windows,
  turn off **View > Pause when covered**. On Wayland it only notices other XWayland windows.

## If something goes wrong

Stipple is new. The Windows version has been tested on only one PC so far, and the Linux version only
on virtual screens and in WSL, so reports from other hardware are welcome.

Settings and a log are in `%APPDATA%\Stipple` on Windows and `~/.config/stipple` on Linux. **Help > About** shows
that folder and opens it. If the picture is broken or the app closes at
startup, update your graphics driver first. On a PC with two graphics cards, try the other one under
**View > Graphics card**.

You can also set the environment variable `STIPPLE_BACKEND` to `gl` (Linux) or `vulkan` to force another way of
drawing. On Windows, Stipple already uses DirectX 12, and `vulkan` can make it close at startup if you have an
Intel driver from 2022 or earlier. Remove the variable again if it doesn't help.

If none of this helps, [open an issue](https://github.com/MagicInUse/stipple/issues) and
attach `stipple.log`. If you have started Stipple again since the problem, attach `stipple.previous.log` too, which
is the log of the run before. They describe your graphics card and what went wrong, and leave out the names of
your apps and audio devices. **Help > If something goes wrong** has a button that opens their folder.

If the graphics driver restarts or is updated, the picture stands still for a moment and then carries on.

## Remove it

On Windows, turn off **File > Start with Windows** if you use it, quit Stipple and delete its folder. Your
settings and the logs are in `%APPDATA%\Stipple`, which you can delete as well.

On Linux, run `./install.sh --remove` if you used the installer, or delete the unpacked folder. Your settings and
the logs are in `~/.config/stipple`.

<details>
<summary><b>Build it yourself</b></summary>

Stipple is written in Rust. Run `cargo build --release --locked` on Windows or Linux.

To build the Windows version on Linux, install `mingw-w64`, run `rustup target add x86_64-pc-windows-gnu`, then
`cargo build --release --locked --target x86_64-pc-windows-gnu`.

`stipple --demo` plays a silent built-in track to the visuals, which helps when working on scenes.
Each scene is defined in [`src/scenes.rs`](src/scenes.rs) and drawn by
[`src/shader.wgsl`](src/shader.wgsl).

</details>

## License

Stipple is free to use, change and share under the [MIT license](LICENSE). The open source
parts it is built on are listed in [licenses/THIRD-PARTY.txt](licenses/THIRD-PARTY.txt).
