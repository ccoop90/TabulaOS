#!/bin/sh
set -eu

mode=448x1000_60.00
if ! xrandr --query | grep -q "^[[:space:]]*$mode[[:space:]]"; then
    xrandr --newmode "$mode" 36.75 448 480 520 592 1000 1003 1013 1038 -hsync +vsync
    xrandr --addmode Virtual-1 "$mode"
fi
xrandr --output Virtual-1 --scale 1x1 --mode "$mode"
