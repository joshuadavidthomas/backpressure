#!/usr/bin/env bash
set -euo pipefail

cat > /app/src/gtfs.py <<'PY'
"""GTFS transit feed parser and next-departure lookup engine."""

from __future__ import annotations

import csv
from collections import defaultdict
from dataclasses import dataclass
from datetime import date, datetime, time, timedelta
from pathlib import Path


@dataclass(frozen=True)
class Stop:
    stop_id: str
    name: str


@dataclass(frozen=True)
class Route:
    route_id: str
    short_name: str
    long_name: str


@dataclass(frozen=True)
class CalendarRule:
    service_id: str
    weekdays: tuple[bool, bool, bool, bool, bool, bool, bool]
    start_date: date
    end_date: date


@dataclass(frozen=True)
class CalendarException:
    service_id: str
    day: date
    exception_type: int


@dataclass(frozen=True)
class Trip:
    trip_id: str
    route_id: str
    service_id: str
    headsign: str
    direction_id: int | None
    wheelchair_accessible: int


@dataclass(frozen=True)
class StopTime:
    trip_id: str
    stop_id: str
    stop_sequence: int
    departure_seconds: int
    pickup_type: int


@dataclass(frozen=True)
class Feed:
    stops: dict[str, Stop]
    routes: dict[str, Route]
    calendars: dict[str, CalendarRule]
    exceptions: dict[date, list[CalendarException]]
    trips: dict[str, Trip]
    stop_times_by_stop: dict[str, list[StopTime]]
    max_sequence_by_trip: dict[str, int]


@dataclass(frozen=True)
class DepartureQuery:
    stop_id: str
    at: datetime
    limit: int = 5
    window_minutes: int = 180
    route_id: str | None = None
    direction_id: int | None = None
    wheelchair_only: bool = False
    headsign_contains: str | None = None
    include_dropoff_only: bool = False


@dataclass(frozen=True)
class Departure:
    trip_id: str
    route_id: str
    route_short_name: str
    headsign: str
    departure_at: datetime
    service_date: date
    gtfs_time: str
    wheelchair_accessible: bool


WEEKDAY_FIELDS = (
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
)


def parse_gtfs_seconds(raw: str) -> int:
    """Parse a GTFS HH:MM:SS string (allowing hours >= 24) into seconds."""
    parts = raw.strip().split(":")
    if len(parts) != 3 or not all(p.isdigit() for p in parts):
        raise ValueError(f"invalid GTFS time: {raw!r}")
    hours, minutes, seconds = (int(p) for p in parts)
    if minutes >= 60 or seconds >= 60:
        raise ValueError(f"invalid GTFS time components: {raw!r}")
    return hours * 3600 + minutes * 60 + seconds


def format_gtfs_time(seconds: int) -> str:
    """Format non-negative seconds since service-day start as HH:MM:SS."""
    if seconds < 0:
        raise ValueError(f"GTFS time seconds must be non-negative: {seconds}")
    hours, rem = divmod(seconds, 3600)
    minutes, secs = divmod(rem, 60)
    return f"{hours:02d}:{minutes:02d}:{secs:02d}"


def _parse_gtfs_date(raw: str) -> date:
    cleaned = raw.strip()
    if len(cleaned) != 8 or not cleaned.isdigit():
        raise ValueError(f"invalid GTFS date: {raw!r}")
    return date(int(cleaned[0:4]), int(cleaned[4:6]), int(cleaned[6:8]))


def _parse_optional_int(raw: str | None, default: int | None = None) -> int | None:
    if raw is None or not raw.strip():
        return default
    return int(raw.strip())


def _read_csv_rows(path: Path, *, required: bool = True) -> list[dict[str, str]]:
    if not path.is_file():
        if required:
            raise ValueError(f"missing required GTFS file: {path}")
        return []
    with path.open("r", encoding="utf-8", newline="") as handle:
        return [
            {k.strip(): (v.strip() if v is not None else "") for k, v in row.items() if k}
            for row in csv.DictReader(handle)
        ]


def _load_calendars(root: Path) -> dict[str, CalendarRule]:
    calendars: dict[str, CalendarRule] = {}
    for row in _read_csv_rows(root / "calendar.txt", required=False):
        rule = CalendarRule(
            service_id=row["service_id"],
            weekdays=tuple(row[day] == "1" for day in WEEKDAY_FIELDS),  # type: ignore[arg-type]
            start_date=_parse_gtfs_date(row["start_date"]),
            end_date=_parse_gtfs_date(row["end_date"]),
        )
        calendars[rule.service_id] = rule
    return calendars


def _load_exceptions(root: Path) -> dict[date, list[CalendarException]]:
    exceptions: dict[date, list[CalendarException]] = defaultdict(list)
    for row in _read_csv_rows(root / "calendar_dates.txt", required=False):
        exc = CalendarException(
            service_id=row["service_id"],
            day=_parse_gtfs_date(row["date"]),
            exception_type=int(row["exception_type"]),
        )
        exceptions[exc.day].append(exc)
    return dict(exceptions)


def _load_stop_times(root: Path) -> tuple[dict[str, list[StopTime]], dict[str, int]]:
    by_stop: dict[str, list[StopTime]] = defaultdict(list)
    max_seq: dict[str, int] = {}
    for row in _read_csv_rows(root / "stop_times.txt"):
        raw_dep = row.get("departure_time") or row.get("arrival_time", "")
        st = StopTime(
            trip_id=row["trip_id"],
            stop_id=row["stop_id"],
            stop_sequence=int(row["stop_sequence"]),
            departure_seconds=parse_gtfs_seconds(raw_dep),
            pickup_type=_parse_optional_int(row.get("pickup_type"), 0) or 0,
        )
        by_stop[st.stop_id].append(st)
        prev = max_seq.get(st.trip_id, -1)
        if st.stop_sequence > prev:
            max_seq[st.trip_id] = st.stop_sequence
    return dict(by_stop), max_seq


def load_feed(feed_dir: Path | str) -> Feed:
    """Load a GTFS feed from a directory of standard CSV files."""
    root = Path(feed_dir)
    stops = {
        row["stop_id"]: Stop(stop_id=row["stop_id"], name=row.get("stop_name", ""))
        for row in _read_csv_rows(root / "stops.txt")
    }
    routes = {
        row["route_id"]: Route(
            route_id=row["route_id"],
            short_name=row.get("route_short_name", ""),
            long_name=row.get("route_long_name", ""),
        )
        for row in _read_csv_rows(root / "routes.txt")
    }
    trips = {
        row["trip_id"]: Trip(
            trip_id=row["trip_id"],
            route_id=row["route_id"],
            service_id=row["service_id"],
            headsign=row.get("trip_headsign", ""),
            direction_id=_parse_optional_int(row.get("direction_id")),
            wheelchair_accessible=_parse_optional_int(row.get("wheelchair_accessible"), 0) or 0,
        )
        for row in _read_csv_rows(root / "trips.txt")
    }
    stop_times_by_stop, max_sequence_by_trip = _load_stop_times(root)
    return Feed(
        stops=stops,
        routes=routes,
        calendars=_load_calendars(root),
        exceptions=_load_exceptions(root),
        trips=trips,
        stop_times_by_stop=stop_times_by_stop,
        max_sequence_by_trip=max_sequence_by_trip,
    )


def active_services_on(feed: Feed, service_date: date) -> set[str]:
    """Return the set of active service IDs for a calendar date."""
    weekday = service_date.weekday()
    active = {
        rule.service_id
        for rule in feed.calendars.values()
        if rule.start_date <= service_date <= rule.end_date and rule.weekdays[weekday]
    }
    for exc in feed.exceptions.get(service_date, ()):
        if exc.exception_type == 1:
            active.add(exc.service_id)
        elif exc.exception_type == 2:
            active.discard(exc.service_id)
    return active


def _validate_query(feed: Feed, query: DepartureQuery) -> None:
    if query.stop_id not in feed.stops:
        raise ValueError(f"unknown stop_id: {query.stop_id!r}")
    if query.limit <= 0:
        raise ValueError("limit must be positive")
    if query.window_minutes <= 0:
        raise ValueError("window_minutes must be positive")


def _matches_trip(trip: Trip, query: DepartureQuery) -> bool:
    if query.route_id is not None and trip.route_id != query.route_id:
        return False
    if query.direction_id is not None and trip.direction_id != query.direction_id:
        return False
    if query.wheelchair_only and trip.wheelchair_accessible != 1:
        return False
    if query.headsign_contains and query.headsign_contains.lower() not in trip.headsign.lower():
        return False
    return True


def _boardable_stop_times(feed: Feed, query: DepartureQuery) -> list[tuple[StopTime, Trip, Route]]:
    candidates: list[tuple[StopTime, Trip, Route]] = []
    for st in feed.stop_times_by_stop.get(query.stop_id, ()):
        if not query.include_dropoff_only and st.pickup_type == 1:
            continue
        if st.stop_sequence >= feed.max_sequence_by_trip.get(st.trip_id, -1):
            continue
        trip = feed.trips.get(st.trip_id)
        if trip is None or not _matches_trip(trip, query):
            continue
        route = feed.routes.get(trip.route_id)
        if route is None:
            continue
        candidates.append((st, trip, route))
    return candidates


def _candidate_service_dates(start: datetime, end: datetime) -> list[date]:
    first = start.date() - timedelta(days=1)
    last = end.date()
    span = (last - first).days + 1
    return [first + timedelta(days=offset) for offset in range(span)]


def next_departures(feed: Feed, query: DepartureQuery) -> list[Departure]:
    """Find upcoming boardable departures matching `query`."""
    _validate_query(feed, query)
    window_end = query.at + timedelta(minutes=query.window_minutes)
    candidates = _boardable_stop_times(feed, query)
    results: list[Departure] = []

    for service_day in _candidate_service_dates(query.at, window_end):
        active = active_services_on(feed, service_day)
        if not active:
            continue
        day_midnight = datetime.combine(service_day, time.min)
        for st, trip, route in candidates:
            if trip.service_id not in active:
                continue
            dep_at = day_midnight + timedelta(seconds=st.departure_seconds)
            if not (query.at <= dep_at <= window_end):
                continue
            results.append(
                Departure(
                    trip_id=trip.trip_id,
                    route_id=route.route_id,
                    route_short_name=route.short_name,
                    headsign=trip.headsign,
                    departure_at=dep_at,
                    service_date=service_day,
                    gtfs_time=format_gtfs_time(st.departure_seconds),
                    wheelchair_accessible=trip.wheelchair_accessible == 1,
                )
            )

    results.sort(key=lambda d: (d.departure_at, d.route_short_name, d.trip_id))
    return results[: query.limit]
PY
