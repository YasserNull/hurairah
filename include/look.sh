# Written by hurairah. A window looked at on a display of its own, which the user does not see:
#   sh look.sh OUT.png SECONDS PAGE            (a page's file or address: a browser installed here opens it)
#   sh look.sh OUT.png SECONDS COMMAND [ARGUMENTS]
# runs the command there, takes a picture after SECONDS, stops it, and says what the picture and the program show.
out=$1; secs=$2; shift 2
case $out in /*) ;; *) out=$PWD/$out ;; esac
d=$(mktemp -d) && chmod 700 "$d" || exit 1
app= ; srv=
end() { for p in $app $srv; do kill "$p" 2>/dev/null; done; sleep 0.3; for p in $app $srv; do kill -9 "$p" 2>/dev/null; done; rm -rf "$d"; }
trap end EXIT; trap 'exit 1' INT TERM
rm -f "$out"
again=$((secs < 10 ? 10 : secs)); [ "$again" -gt 20 ] && again=20
again=${LOOK_AGAIN:-$again}
colours() { command -v convert >/dev/null && convert "$1" -format %k info: 2>/dev/null; }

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
      datareporting.policy.dataSubmissionEnabled false browser.sessionstore.resume_from_crash false > "$d/prof/user.js"
    b=$1; shift; set -- "$b" --no-remote --profile "$d/prof" --kiosk "$@" ;;
  chromium*|google-chrome*|chrome*)
    b=$1; shift; set -- "$b" --user-data-dir="$d/prof" --no-first-run --ozone-platform-hint=auto --kiosk "$@" ;;
esac

if command -v weston >/dev/null && command -v weston-screenshooter >/dev/null; then
  x=; command -v Xwayland >/dev/null && x=--xwayland
  # the display is started; when it does not come up, once more, drawn without the graphics card
  start() {
    env -u DISPLAY -u WAYLAND_DISPLAY XDG_RUNTIME_DIR="$d" "$@" weston --backend=headless --renderer=gl --width=1280 --height=800 \
      --socket=look --shell=kiosk-shell.so --idle-time=0 --debug $x >"$d/srv.log" 2>&1 & srv=$!
    i=0; while [ ! -S "$d/look" ] && [ $i -lt 100 ] && kill -0 $srv 2>/dev/null; do sleep 0.1; i=$((i+1)); done
    [ -S "$d/look" ] && return 0
    if kill -0 $srv 2>/dev/null; then why="still waiting after 10 s"; kill -9 $srv; else wait $srv; why="it ended with exit code $?"; fi
    return 1
  }
  start || start LIBGL_ALWAYS_SOFTWARE=1 || { echo "look: the hidden display did not start ($why):"; tail -5 "$d/srv.log"; exit 1; }
  sleep 0.3
  n=$(sed -n 's/.*xserver listening on display \(:[0-9]*\).*/\1/p' "$d/srv.log" | head -1)
  env -u DISPLAY ${n:+DISPLAY=$n} XDG_RUNTIME_DIR="$d" WAYLAND_DISPLAY=look XDG_SESSION_TYPE=wayland MOZ_ENABLE_WAYLAND=1 "$@" >"$d/app.log" 2>&1 & app=$!
  sleep "$secs"
  kill -0 $app 2>/dev/null && alive=yes || alive=no
  shoot() { (cd "$d" && XDG_RUNTIME_DIR="$d" WAYLAND_DISPLAY=look timeout 10 weston-screenshooter >/dev/null 2>&1); mv "$d"/*.png "$out" 2>/dev/null; }
  shoot
  # a slow start (a busy machine, graphics with no card) is not a blank work: once more after a second wait
  if [ $alive = yes ] && [ "$(colours "$out")" = 1 ]; then sleep "$again"; shoot; secs="$secs and again after $again more"; fi
else
  export again; xvfb-run -a -s '-screen 0 1280x800x24' sh -c 'out=$1; secs=$2; d=$3; shift 3
    "$@" >"$d/app.log" 2>&1 & a=$!; sleep "$secs"; kill -0 $a 2>/dev/null && : >"$d/alive"; import -window root "$out"
    if [ -e "$d/alive" ] && [ "$(convert "$out" -format %k info:)" = 1 ]; then sleep "$again"; import -window root "$out"; fi; kill $a' look "$out" "$secs" "$d" "$@"
  [ -e "$d/alive" ] && alive=yes || alive=no
fi

if [ $alive = yes ]; then echo "the program was still running after $secs seconds"; else echo "the program had ended before the picture was taken"; fi
[ -s "$out" ] || { echo "look: no picture was taken"; tail -5 "$d/app.log"; exit 1; }
if command -v convert >/dev/null; then
  c=$(colours "$out")
  echo "picture: $out, $(convert "$out" -format '%wx%h' info:), $c colours"
  echo "average colours, 8 across and 5 down:"
  convert "$out" -resize '8x5!' -depth 8 txt:- | sed -n 's/.*\(#[0-9A-Fa-f]\{6\}\).*/\1/p' | paste -d' ' - - - - - - - -
  if [ "$c" -le 1 ]; then echo "NOTHING IS DRAWN: the whole picture is one colour. The work does not show anything here."; fi
else
  echo "picture: $out"
fi
grep -avE 'Gdk-|gdk_seat|dconf|glxtest|UA override|DBus|OnProxyReady|nsSigHandlers|MESA|failed to open device|^ *$' "$d/app.log" | tail -8 | cut -c1-300 | sed 's/^/program: /'
[ "${c:-2}" -gt 1 ]
