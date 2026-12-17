# GTFS Next-Departure Engine

Implement the GTFS transit feed parser and next-departure lookup engine in `/app/src/gtfs.py` so that the public test suite in `/app/tests/test_gtfs.py` passes completely.

## Requirements

Keep the public API declared in `/app/src/gtfs.py` (`Feed`, `Departure`, `DepartureQuery`, `load_feed`, `next_departures`, `parse_gtfs_seconds`, `format_gtfs_time`, `active_services_on`) and satisfy all behaviors tested in `/app/tests/test_gtfs.py`:

- Parse standard GTFS CSV files (`stops.txt`, `routes.txt`, `calendar.txt`, `calendar_dates.txt`, `trips.txt`, `stop_times.txt`) from a feed directory (`calendar.txt` and `calendar_dates.txt` are each optional, though at least one defines service).
- Support GTFS post-midnight times (`>= 24:00:00`, e.g., `25:15:00` belongs to the previous service day).
- Combine `calendar.txt` date ranges and weekday flags with `calendar_dates.txt` additions (`exception_type=1`) and removals (`exception_type=2`).
- Exclude drop-off-only stops (`pickup_type=1`) unless `include_dropoff_only=True`, and never offer the final stop of a trip as a boardable departure.
- Support filtering by `route_id`, `direction_id`, `wheelchair_only`, and case-insensitive `headsign_contains`, returning up to `limit` departures within `window_minutes` sorted deterministically by departure time, route short name, and trip ID.
- Validate inputs and raise `ValueError` for invalid timestamps, unknown stops, or non-positive limits/windows.

Do not modify `/app/tests/test_gtfs.py`. Run `pytest` to verify your implementation.
