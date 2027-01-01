# The world land map (`land.bin`)

A hint for the routing sketch. It never answers a safety question: the
charts do.

## Source and licence

Natural Earth 1:50m land (`ne_50m_land`), version 4.1.0, from
https://www.naturalearthdata.com. Public domain
(https://www.naturalearthdata.com/about/terms-of-use/): no permission or
credit is needed. Made with Natural Earth.

The copy used is `crates/dhruva-charts/data/naturalearth/basemap_low.shp`
in dhruva-nav.

## Make it again

    cargo run --release -p make-landmap -- \
      ../dhruva-nav/crates/dhruva-charts/data/naturalearth/basemap_low.shp \
      crates/passage/data/open.txt crates/passage/data/land.bin

`open.txt` lists boxes to hold as water.

## What is in it

Cells of 0.02°. A cell is land only if all of it is land: a cell the coast
touches, or with any water, is water. The 0.1° cells are worked out on
load: land when all 25 fine cells are.

Bytes `DHLM` and 1, then 9,000 rows from 90° S: the number of land runs,
and for each run the gap since the last one and its length in cells,
counted from 180° W. All numbers are little-endian base-128.

## Where the map is more open than the world

Land narrower than about a cell does not stop a way: the Corinth isthmus
leaks at 0.1° (not at 0.02°). The charts decide. Lakes and canals are not
in the source.
