# NeoGrotesk HOI Lab (`A`, `a`)

Minimal two-glyph laboratory font (`wght` `100–900`, `opsz` `14–144`) built to test Higher-Order Interpolation (HOI) on the classic Neo-Grotesk double-story `a`:

- **Regular (`wght=400`)** carries the classic Neo-Grotesk curved bottom-right tail spur and generous open teardrop counter.
- **Black (`wght=900`)** retracts the tail into a heavy flat-bottomed flared foot and compacts the counter into a steep teardrop.
- **Why HOI:** Linear interpolation between Regular and Black pinches the curved tail into an awkward lump and collapses the inner counter too early at Semibold/Bold (`600–700`). Two cubic HOI trajectories (`tail_to_foot_hoi` and `counter_and_aperture_hoi`) keep the curve graceful and the counter bright through Bold, then resolve crisply into Black—with zero extra intermediate master folders.
