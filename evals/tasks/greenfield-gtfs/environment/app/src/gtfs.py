"""GTFS transit feed parser and next-departure lookup engine."""

from __future__ import annotations

from dataclasses import dataclass
from datetime import date, datetime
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


def parse_gtfs_seconds(raw: str) -> int:
    """Parse a GTFS HH:MM:SS string (allowing hours >= 24) into seconds."""
    raise NotImplementedError


def format_gtfs_time(seconds: int) -> str:
    """Format non-negative seconds since service-day start as HH:MM:SS."""
    raise NotImplementedError


def load_feed(feed_dir: Path | str) -> Feed:
    """Load a GTFS feed from a directory of standard CSV files."""
    raise NotImplementedError


def active_services_on(feed: Feed, service_date: date) -> set[str]:
    """Return the set of active service IDs for a calendar date."""
    raise NotImplementedError


def next_departures(feed: Feed, query: DepartureQuery) -> list[Departure]:
    """Find upcoming boardable departures matching `query`."""
    raise NotImplementedError
