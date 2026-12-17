#!/usr/bin/env bash
# Refresh the artwork for "openbench shashin" on Linux with util-linux's script and Perl.
# git submodule update --init tools/video-to-ascii
# bash tools/render-shashin.sh /path/to/shashin.webp
set -euo pipefail
picture=$(realpath -e -- "$1")
export picture
cd "$(dirname "$0")/.."

# video-to-ascii sizes the frame from its terminal. Capture both modes at
# the same resolution so the CLI can use its ASCII palette at any window size.
capture() {
    mode="$1" script -qec '
        stty rows 198 cols 256 &&
        exec cargo run --quiet --release --locked --manifest-path tools/video-to-ascii/Cargo.toml \
            -- "$mode" image "$picture"
    ' /dev/null
}

# Each block carries its original RGB foreground. The source is monochrome.
# Keep only the intensities and printable glyphs, never terminal commands.
{ capture fullwidth-only && capture ascii; } | perl -e '
    use strict;
    use warnings;
    local $/;
    my $output = <STDIN>;
    my @gray = ($output =~ /\e\[38;2;(\d+);\1;\1m\xE2\x96\x88/g);
    my @text = ($output =~ /\e\[38;2;\d+;\d+;\d+m([!-~])/g);
    die "Unexpected converter output\n" unless @gray == 256 * 198 && @text == @gray;
    my @palette;
    @palette[@gray] = @text;
    die "Incomplete grayscale palette\n" if grep { !defined $palette[$_] } 0..255;
    open my $frame, ">", "src/shashin.gray" or die $!;
    print $frame pack("C*", @gray);
    open my $ramp, ">", "src/shashin.txt" or die $!;
    print $ramp @palette, "\n";
'
