# Written by hurairah. A window looked at on a display of its own, which the user does not see:
#   sh look.sh OUT.png SECONDS PAGE            (a page's file or address: a browser installed here opens it)
#   sh look.sh OUT.png SECONDS COMMAND [ARGUMENTS]
# runs the command there, takes a picture after SECONDS, stops it, and says what the picture and the program show.
# With LOOK_INPUT='click key:space key:Up' (xdotool's key names; click or click:X,Y) it then plays: a second picture a
# second later, the input sent, a third picture, and it says whether the work moves by itself and answers the input.
out=$1; secs=$2; shift 2
case $out in /*) ;; *) out=$PWD/$out ;; esac
d=$(mktemp -d) && chmod 700 "$d" || exit 1
app= ; srv=
end() { for p in $app $srv; do kill "$p" 2>/dev/null; done; sleep 0.3; for p in $app $srv; do kill -9 "$p" 2>/dev/null; done; rm -rf "$d"; }
# (PIPE and HUP: the one who asked is gone; the shell would end there without its EXIT trap, and leave the browser running)
trap end EXIT; trap 'exit 1' INT TERM HUP PIPE
rm -f "$out"
again=$((secs < 10 ? 10 : secs)); [ "$again" -gt 20 ] && again=20
again=${LOOK_AGAIN:-$again}
# what the page said that matters (its errors, its console), each line once; the browser's own lines are left out
# ($1: the log to read, the whole of it when none is given)
said() {
  log=${1:-$d/app.log}
  # its scripts that were asked for and never came
  sed -n 's/.*ScriptLoadRequest (\([0-9a-f]*\)): Start \([A-Za-z]*\) Load (url = \(.*\))$/S \1 \2 \3/p; s/.*ScriptLoadRequest (\([0-9a-f]*\)): Stream complete.*/E \1/p' "$log" | awk '
    $1 == "E" { got[$2] = 1; any = 1 } $1 == "S" && $4 ~ /^(file|https?):/ { how[$2] = $3; url[$2] = $4; ids[++n] = $2 }
    END { for (i = 1; i <= n; i++) if (got[ids[i]]) done[url[ids[i]]] = 1
      for (i = 1; i <= n; i++) { k = ids[i]; u = url[k]; if (!(u in done) && (any || (how[k] == "Module" && u ~ /^file:/))) { done[u] = 1; print how[k], u } } }' | while read -r how u; do
      case $u in
        file:*) if [ "$how" = Module ]; then echo "error: the browser did not load $u: a page opened from disk may not load a module file (type=\"module\" with src, import); load it as a plain script, or the page needs a server"; else echo "error: the browser did not load $u"; fi ;;
        *) echo "error: $u had not loaded when the picture was taken" ;;
      esac
    done
  sed -n 's/.*ScriptLoadRequest ([0-9a-f]*): Start [A-Za-z]* Load (url = file:\/\/\(.*\))$/\1/p' "$log" | sort -u | while read -r f; do [ -e "$f" ] || case $f in *%*) ;; *) echo "error: there is no file $f" ;; esac; done
  grep -aE '^(JavaScript (error|warning)|console\.(error|warn|log|info|debug)): ' "$log" | grep -avE 'resource://|chrome://|moz-extension|RSLoader|un-needed interventions|still-not-active|"%c%s' |
    sed 's/^JavaScript //; s/^\(warning\|error\): , line 0: /\1: /' | awk '!seen[$0]++'
}
# the first pixel's colour: the whole picture's, where it has only one
colour() { convert "$1" -crop 1x1+0+0 -alpha off -depth 8 txt:- 2>/dev/null | sed -n 's/.*\(#[0-9A-Fa-f]\{6\}\).*/\1/p'; }
# LOOK_EMPTY=1: an empty window is what was asked for. Is one open? The display showed another colour before the program
empty() { [ -n "$LOOK_EMPTY" ] && opened; }
opened() { [ "$alive" = yes ] && [ -n "$was" ] && [ "$(colours "$out")" = 1 ] && [ "$(colour "$out")" != "$was" ]; }
was=
colours() { command -v convert >/dev/null && convert "$1" -format %k info: 2>/dev/null; }
# pixels that differ between two pictures (small shades of difference left out)
differ() { compare -metric AE -fuzz 4% "$1" "$2" null: 2>&1 | sed -n '1s/^\([0-9.e+]*\).*/\1/p' | awk '{ printf "%d", $1 }'; }
# the play: the log's length is marked, a second picture is taken a second later, the input is sent with xdotool on the
# X display $1, and a third picture is taken; what it found goes to $d/play. ($2: how a picture is taken.) The pointer is
# moved over the window first: with no window manager the keys go to the window under it.
play() {
  wc -l < "$d/app.log" > "$d/mark"
  cp "$out" "$d/p1.png"; sleep 1; $2; cp "$out" "$d/p2.png"
  for i in $LOOK_INPUT; do
    case $i in
      key:*) DISPLAY=$1 xdotool mousemove 640 400 key "${i#key:}" ;;
      click:*) xy=${i#click:}; DISPLAY=$1 xdotool mousemove "${xy%,*}" "${xy#*,}" click 1 ;;
      click) DISPLAY=$1 xdotool mousemove 640 400 click 1 ;;
    esac >/dev/null 2>&1
    sleep 0.3
  done
  sleep "${LOOK_PLAY_SECS:-2}"; $2; cp "$out" "$d/p3.png"
  : > "$d/played"
}
# can the play run on this display? (the input needs xdotool, and an X display for the window)
plays() { [ -n "$LOOK_INPUT" ] && command -v xdotool >/dev/null && command -v compare >/dev/null; }

# (the word of the lines above, taken along with the address)
[ "$1" = PAGE ] && [ $# -gt 1 ] && shift

# a page by itself: the browser is found here
page=; case $1 in *://*) page=$1 ;; *.html|*.htm|*.svg|*.xhtml) [ -f "$1" ] && page=file://$(realpath "$1") ;; esac
if [ -n "$page" ]; then
  shift; b=
  for n in firefox firefox-esr chromium chromium-browser google-chrome; do command -v $n >/dev/null && { b=$n; break; }; done
  [ -n "$b" ] || { echo "look: no browser is installed here (firefox, chromium, google-chrome)"; exit 1; }
  echo "opened $page in $b"
  set -- "$b" "$page" "$@"
fi
command -v "$1" >/dev/null || { echo "look: there is no program $1; for a page give its file or its address, for a program its command"; exit 1; }

# a browser needs a profile of its own, or it opens the page in the user's window; its own headless mode has no graphics
case ${1##*/} in
  firefox*)
    mkdir "$d/prof"
    printf 'user_pref("%s",%s);\n' browser.shell.checkDefaultBrowser false browser.aboutwelcome.enabled false \
      datareporting.policy.dataSubmissionEnabled false browser.sessionstore.resume_from_crash false browser.dom.window.dump.enabled true \
      devtools.console.stdout.content true extensions.enabledScopes 0 extensions.webcompat.enable_interventions false \
      app.normandy.enabled false > "$d/prof/user.js"
    export MOZ_LOG=ScriptLoader:4; page=${page:-yes}
    b=$1; shift; set -- "$b" --no-remote --profile "$d/prof" --kiosk "$@" ;;
  chromium*|google-chrome*|chrome*)
    b=$1; shift; set -- "$b" --user-data-dir="$d/prof" --no-first-run --ozone-platform-hint=auto --enable-logging=stderr --kiosk "$@" ;;
esac

if command -v weston >/dev/null && command -v weston-screenshooter >/dev/null; then
  x=; command -v Xwayland >/dev/null && x=--xwayland
  # the display is started; when it does not come up in 10 s, once more with 30 s (a machine under load), drawn without
  # the graphics card
  most=100
  # a black window on the display's own black cannot be told from none: a real run opened one. Where an empty window is
  # asked for, the display has a colour that no window has
  conf=; [ -n "$LOOK_EMPTY" ] && printf '[shell]\nbackground-color=0xff2f6b4d\n' > "$d/weston.ini" && conf=--config=$d/weston.ini
  start() {
    env -u DISPLAY -u WAYLAND_DISPLAY XDG_RUNTIME_DIR="$d" "$@" weston --backend=headless --renderer=gl --width=1280 --height=800 \
      --socket=look --shell=kiosk-shell.so --idle-time=0 --debug $conf $x >"$d/srv.log" 2>&1 & srv=$!
    i=0; while [ ! -S "$d/look" ] && [ $i -lt $most ] && kill -0 $srv 2>/dev/null; do sleep 0.1; i=$((i+1)); done
    [ -S "$d/look" ] && return 0
    if kill -0 $srv 2>/dev/null; then why="still waiting after $((most / 10)) s"; kill -9 $srv; else wait $srv; why="it ended with exit code $?"; fi
    return 1
  }
  begun() { start || { most=300; start LIBGL_ALWAYS_SOFTWARE=1; } || { echo "look: the hidden display did not start ($why):"; tail -5 "$d/srv.log"; exit 1; }; sleep 0.3; }
  begun
  # A display drawn by the graphics card can give its pictures upside down (weston 16 does). Asked once of each version: a
  # small picture, red over blue, is shown and looked at, on a display of its own (it can end when that program does).
  turn=; ver=$(weston --version 2>/dev/null | head -1); known=${HURAIRAH_HOME:-$HOME/.hurairah}/look.flip
  if [ "$(sed -n 1p "$known" 2>/dev/null)" = "$ver" ]; then turn=$(sed -n 2p "$known")
  elif command -v weston-image >/dev/null && command -v convert >/dev/null; then
    mkdir "$d/ref"; convert -size 300x150 xc:red -size 300x150 xc:blue -append "$d/ref/a.png"
    XDG_RUNTIME_DIR="$d" WAYLAND_DISPLAY=look weston-image "$d/ref/a.png" >/dev/null 2>&1 & img=$!
    i=0; while [ -z "$turn" ] && [ $i -lt 12 ]; do
      i=$((i+1)); sleep 0.3
      (mkdir -p "$d/ref/s" && cd "$d/ref/s" && XDG_RUNTIME_DIR="$d" WAYLAND_DISPLAY=look timeout 10 weston-screenshooter >/dev/null 2>&1; mv ./*.png ../b.png 2>/dev/null)
      turn=$(convert "$d/ref/b.png" -resize '1x4!' -depth 8 -format '%[fx:int(255*p{0,1}.r)] %[fx:int(255*p{0,1}.b)] %[fx:int(255*p{0,2}.r)] %[fx:int(255*p{0,2}.b)]' info: 2>/dev/null |
        awk '{ if ($1 > $2 + 9 && $4 > $3 + 9) print "no"; else if ($2 > $1 + 9 && $3 > $4 + 9) print "yes" }')
    done
    kill $img $srv 2>/dev/null; wait $img $srv 2>/dev/null; rm -f "$d/look" "$d/look.lock"
    [ -n "$turn" ] && [ -d "${known%/*}" ] && printf '%s\n%s\n' "$ver" "$turn" > "$known"
    begun
  fi
  n=$(sed -n 's/.*xserver listening on display \(:[0-9]*\).*/\1/p' "$d/srv.log" | head -1)
  begin() { env -u DISPLAY ${n:+DISPLAY=$n} XDG_RUNTIME_DIR="$d" WAYLAND_DISPLAY=look XDG_SESSION_TYPE=wayland MOZ_ENABLE_WAYLAND=1 "$@" >"$d/app.log" 2>&1 & app=$!; }
  # the play sends its input with xdotool, which reaches only windows of the X display (Xwayland): the window goes there
  if plays && [ -n "$n" ]; then
    begin() { env -u WAYLAND_DISPLAY DISPLAY=$n XDG_RUNTIME_DIR="$d" XDG_SESSION_TYPE=x11 MOZ_ENABLE_WAYLAND=0 GDK_BACKEND=x11 "$@" >"$d/app.log" 2>&1 & app=$!; }
  fi
  shoot() { (cd "$d" && XDG_RUNTIME_DIR="$d" WAYLAND_DISPLAY=look timeout 10 weston-screenshooter >/dev/null 2>&1); mv "$d"/*.png "$out" 2>/dev/null && [ "$turn" = yes ] && convert "$out" -flip "$out"; }
  shoot; [ "$(colours "$out")" = 1 ] && was=$(colour "$out"); rm -f "$out"
  begin "$@"
  sleep "$secs"
  # the graphics card had no room for the page (a model can fill its memory): that is no fault of the work, so the page
  # is opened again and drawn by the processor
  if [ -n "$page" ] && [ -z "$LIBGL_ALWAYS_SOFTWARE" ] && grep -aqE 'WebGL creation failed|FEATURE_FAILURE_WEBGL|WebGL context was lost|CONTEXT_LOST_WEBGL' "$d/app.log"; then
    kill $app 2>/dev/null; i=0; while kill -0 $app 2>/dev/null && [ $i -lt 30 ]; do sleep 0.1; i=$((i+1)); done; kill -9 $app 2>/dev/null; wait $app 2>/dev/null
    echo "the graphics card gave the page no WebGL: opened again, drawn by the processor"
    begin LIBGL_ALWAYS_SOFTWARE=1 "$@"
    sleep $((secs < 8 ? secs * 2 : secs))
  fi
  code=; if kill -0 $app 2>/dev/null; then alive=yes; else alive=no; wait $app; code=" (exit code $?)"; fi
  shoot
  # a slow start (a busy machine, graphics with no card) is not a blank work: once more after a second wait
  # (a page that says why it shows nothing gets a short one)
  if [ $alive = yes ] && [ "$(colours "$out")" = 1 ] && ! empty; then
    [ "$again" -gt 3 ] && said | grep -q '^error' && again=3
    w=0; while [ $w -lt "$again" ] && [ "$(colours "$out")" = 1 ]; do s=$((again - w < 3 ? again - w : 3)); sleep $s; w=$((w + s)); shoot; done
    secs="$secs and again after $w more"
  fi
  if ! plays || [ -z "$n" ]; then
    [ -n "$LOOK_INPUT" ] && echo "the play could not run here: it needs xdotool, ImageMagick's compare and the hidden display's X server (Xwayland)" > "$d/noplay"
  elif kill -0 $app 2>/dev/null && [ "$(colours "$out")" != 1 ]; then play "$n" shoot
  fi
else
  play=; plays && play=yes
  [ -n "$LOOK_INPUT" ] && [ -z "$play" ] && echo "the play could not run here: it needs xdotool and ImageMagick's compare" > "$d/noplay"
  export again LOOK_INPUT LOOK_PLAY_SECS play; xvfb-run -a -s '-screen 0 1280x800x24' sh -c 'out=$1; secs=$2; d=$3; shift 3
    "$@" >"$d/app.log" 2>&1 & a=$!; sleep "$secs"; kill -0 $a 2>/dev/null && : >"$d/alive"; import -window root "$out"
    if [ -e "$d/alive" ] && [ "$(convert "$out" -format %k info:)" = 1 ]; then sleep "$again"; import -window root "$out"; : > "$d/again"; fi
    if [ -n "$play" ] && kill -0 $a 2>/dev/null && [ "$(convert "$out" -format %k info:)" != 1 ]; then
      wc -l < "$d/app.log" > "$d/mark"; cp "$out" "$d/p1.png"; sleep 1; import -window root "$d/p2.png"
      for i in $LOOK_INPUT; do
        case $i in
          key:*) xdotool mousemove 640 400 key "${i#key:}" ;;
          click:*) xy=${i#click:}; xdotool mousemove "${xy%,*}" "${xy#*,}" click 1 ;;
          click) xdotool mousemove 640 400 click 1 ;;
        esac >/dev/null 2>&1
        sleep 0.3
      done
      sleep "${LOOK_PLAY_SECS:-2}"; import -window root "$d/p3.png"; cp "$d/p3.png" "$out"; : > "$d/played"
    fi; kill $a' look "$out" "$secs" "$d" "$@"
  [ -e "$d/alive" ] && alive=yes || alive=no
  # (said as the other display says it: the picture was taken once more after a second wait)
  [ -e "$d/again" ] && secs="$secs and again after $again more"
fi

if [ $alive = yes ]; then echo "the program was still running after $secs seconds"; else echo "the program had ended before the picture was taken$code"; fi
[ -s "$out" ] || { echo "look: no picture was taken"; tail -5 "$d/app.log"; exit 1; }
if command -v convert >/dev/null; then
  c=$(colours "$out")
  echo "picture: $out, $(convert "$out" -format '%wx%h' info:), $c colours"
  echo "average colours, 8 across and 5 down:"
  convert "$out" -resize '8x5!' -depth 8 txt:- | sed -n 's/.*\(#[0-9A-Fa-f]\{6\}\).*/\1/p' | paste -d' ' - - - - - - - -
  if [ "$c" -gt 1 ]; then
    convert "$out" -alpha off -depth 8 -format %c histogram:info: | sed -n 's/^ *\([0-9]*\):.*\(#[0-9A-Fa-f]\{6\}\).*/\1 \2/p' | sort -rn |
      awk 'function v(h, i) { return (index("0123456789ABCDEF", substr(h, i, 1)) - 1) * 16 + index("0123456789ABCDEF", substr(h, i + 1, 1)) - 1 }
        # shades of a colour that is there already are left out, but for a large part of the picture: they took every line, and a
        # small thing of its own colour none
        { r = v($2, 2); g = v($2, 4); b = v($2, 6); for (k = 1; k <= n; k++) { x = r - R[k]; y = g - G[k]; z = b - B[k]; if ($1 < 50000 && x * x + y * y + z * z < 2500) next }
          R[++n] = r; G[n] = g; B[n] = b; print; if (n == 9) exit }' > "$d/top"
    read -r _ back < "$d/top"
    echo "background $back; the other main colours, and the box from the first to the last pixel of each:"
    sed 1d "$d/top" | while read -r n col; do
      convert "$out" -alpha off -fill "$([ "$col" = "#000000" ] && echo white || echo black)" +opaque "$col" -format '%@' info: 2>/dev/null |
        sed 's/\([0-9]*\)x\([0-9]*\)+\([0-9]*\)+\([0-9]*\)/\1 \2 \3 \4/' | { read -r w h x y; echo "  $col $n pixels, x $x to $((x + w - 1)), y $y to $((y + h - 1))"; }
    done
    echo "the picture as text, 64 across and 25 down (a space is the background, . to @ how far the strongest pixel there is from it):"
    convert "$out" -alpha off \( +clone -fill "$back" -colorize 100 \) -compose difference -composite -colorspace Gray -morphology Dilate Rectangle:21x33 -sample '64x25!' -depth 8 txt:- |
      sed -n 's/^\([0-9]*\),.*#\([0-9A-F][0-9A-F]\).*/\1 \2/p' | awk 'BEGIN { l = " .:-=+*#%@"; h = "0123456789ABCDEF" } { v = (index(h, substr($2, 1, 1)) - 1) * 16 + index(h, substr($2, 2, 1)) - 1; s = s substr(l, v < 12 ? 1 : 2 + int(v * 8 / 255), 1); if ($1 == 63) { sub(/ +$/, "", s); print "|" s; s = "" } }'
  fi
  if empty; then
    echo "THE WINDOW IS OPEN AND EMPTY, as the request asks: it fills the picture with $(colour "$out"), and the display without it is $was. This is the proof that it opens: nothing more is needed to show it."
    c=2
  elif opened; then echo "NOTHING IS DRAWN: a window is open ($(colour "$out"); the display without it is $was), but it is empty: the whole picture is one colour."
  elif [ "$c" -le 1 ]; then echo "NOTHING IS DRAWN: the whole picture is one colour. The work does not show anything here."; fi
else
  echo "picture: $out"
fi
if [ -n "$page" ] && [ -s "$d/app.log" ]; then
  said > "$d/said"
  if [ -s "$d/said" ]; then echo "the page said:"; grep '^error' "$d/said" | head -8 | cut -c1-400; grep -v '^error' "$d/said" | head -8 | cut -c1-300; else echo "the page said nothing: no error, no console line"; fi
else
  grep -avE 'Gdk-|gdk_seat|dconf|glxtest|UA override|DBus|OnProxyReady|nsSigHandlers|MESA|failed to open device|^ *$' "$d/app.log" | tail -8 | cut -c1-300 | sed 's/^/program: /'
fi
# the play: does it move by itself, does it answer the input, and what did it say after the input
answered=yes
if [ -e "$d/played" ] && [ -s "$d/p2.png" ] && [ -s "$d/p3.png" ]; then
  self=$(differ "$d/p1.png" "$d/p2.png"); after=$(differ "$d/p2.png" "$d/p3.png")
  echo "the play: input $LOOK_INPUT"
  if [ "${self:-0}" -gt 200 ]; then echo "  it moves by itself: ${self} pixels changed in one second without input"; else echo "  it stands still without input"; fi
  if [ "${after:-0}" -gt 200 ]; then echo "  after the input: ${after} pixels changed"
  elif [ "${self:-0}" -le 200 ]; then answered=no; echo "  NOTHING ANSWERED THE INPUT: the picture is the same before and after it, and it was standing still"
  else echo "  after the input: ${after} pixels changed"; fi
  tail -n +$(( $(cat "$d/mark" 2>/dev/null || echo 0) + 1 )) "$d/app.log" > "$d/after.log"
  if [ -n "$page" ]; then said "$d/after.log" | grep '^error' | head -5 | cut -c1-300 | sed 's/^/  after the input the page said: /'; fi
  [ -n "$page" ] && said "$d/after.log" | grep -q '^error' && answered=no
elif [ -e "$d/noplay" ]; then cat "$d/noplay"
fi
[ "${c:-2}" -gt 1 ] && [ $answered = yes ]
