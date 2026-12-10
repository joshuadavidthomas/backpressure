"""Public test suite for the GTFS next-departure engine."""

from __future__ import annotations

import sys
from datetime import date, datetime
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

from gtfs import (
    DepartureQuery,
    active_services_on,
    format_gtfs_time,
    load_feed,
    next_departures,
    parse_gtfs_seconds,
)


def write_feed(tmp_path: Path, files: dict[str, str]) -> Path:
    for name, body in files.items():
        (tmp_path / name).write_text(body.strip() + "\n", encoding="utf-8")
    return tmp_path


@pytest.fixture()
def sample_feed(tmp_path: Path):
    write_feed(
        tmp_path,
        {
            "stops.txt": """
stop_id,stop_name
S1,Central Station
S2,Harbor Plaza
S3,Airport Terminal
""",
            "routes.txt": """
route_id,route_short_name,route_long_name
R1,10,Downtown Express
R2,22,Crosstown Local
R3,N1,Night Owl
""",
            "calendar.txt": """
service_id,monday,tuesday,wednesday,thursday,friday,saturday,sunday,start_date,end_date
WK,1,1,1,1,1,0,0,20260101,20261231
SAT,0,0,0,0,0,1,0,20260101,20261231
SUN,0,0,0,0,0,0,1,20260101,20261231
""",
            "calendar_dates.txt": """
service_id,date,exception_type
WK,20260703,2
HOL,20260703,1
SAT,20260704,2
SUN,20260704,1
""",
            "trips.txt": """
route_id,service_id,trip_id,trip_headsign,direction_id,wheelchair_accessible
R1,WK,T_WK_1,Airport Express,0,1
R1,WK,T_WK_2,Downtown Return,1,0
R2,WK,T_WK_3,Harbor Loop,0,1
R3,WK,T_OWL_FRI,Night Owl North,0,1
R1,SAT,T_SAT_1,Saturday Express,0,1
R2,SUN,T_SUN_1,Sunday Local,0,0
R1,HOL,T_HOL_1,Holiday Special,0,1
""",
            "stop_times.txt": """
trip_id,arrival_time,departure_time,stop_id,stop_sequence,pickup_type
T_WK_1,08:00:00,08:00:00,S1,1,0
T_WK_1,08:20:00,08:20:00,S2,2,0
T_WK_1,08:45:00,08:45:00,S3,3,0
T_WK_2,08:15:00,08:15:00,S3,1,0
T_WK_2,08:30:00,08:30:00,S1,2,0
T_WK_2,08:50:00,08:50:00,S2,3,0
T_WK_3,08:05:00,08:05:00,S1,1,1
T_WK_3,08:25:00,08:25:00,S2,2,0
T_WK_3,08:40:00,08:40:00,S3,3,0
T_OWL_FRI,23:50:00,23:50:00,S1,1,0
T_OWL_FRI,24:15:00,24:15:00,S2,2,0
T_OWL_FRI,25:05:00,25:05:00,S1,3,0
T_OWL_FRI,25:30:00,25:30:00,S3,4,0
T_SAT_1,00:20:00,00:20:00,S1,1,0
T_SAT_1,00:45:00,00:45:00,S2,2,0
T_SAT_1,01:10:00,01:10:00,S3,3,0
T_SUN_1,09:00:00,09:00:00,S1,1,0
T_SUN_1,09:30:00,09:30:00,S3,2,0
T_HOL_1,10:00:00,10:00:00,S1,1,0
T_HOL_1,10:30:00,10:30:00,S3,2,0
""",
        },
    )
    return load_feed(tmp_path)


class TestTimeParsing:
    def test_standard_times(self) -> None:
        assert parse_gtfs_seconds("00:00:00") == 0
        assert parse_gtfs_seconds("08:30:15") == 8 * 3600 + 30 * 60 + 15
        assert parse_gtfs_seconds("23:59:59") == 86399

    def test_post_midnight_times(self) -> None:
        assert parse_gtfs_seconds("24:00:00") == 86400
        assert parse_gtfs_seconds("25:15:30") == 25 * 3600 + 15 * 60 + 30
        assert parse_gtfs_seconds("  27:05:00 ") == 27 * 3600 + 5 * 60

    def test_single_digit_hour_allowed(self) -> None:
        assert parse_gtfs_seconds("7:05:00") == 7 * 3600 + 5 * 60

    @pytest.mark.parametrize("bad", ["", "12:60:00", "12:00:60", "-1:00:00", "12:00", "ab:cd:ef"])
    def test_invalid_times_raise(self, bad: str) -> None:
        with pytest.raises(ValueError):
            parse_gtfs_seconds(bad)

    def test_format_gtfs_time(self) -> None:
        assert format_gtfs_time(0) == "00:00:00"
        assert format_gtfs_time(25 * 3600 + 5 * 60 + 9) == "25:05:09"
        with pytest.raises(ValueError):
            format_gtfs_time(-1)


class TestCalendarResolution:
    def test_weekday_active(self, sample_feed) -> None:
        # 2026-07-02 is Thursday
        assert active_services_on(sample_feed, date(2026, 7, 2)) == {"WK"}

    def test_removed_and_added_exception(self, sample_feed) -> None:
        # 2026-07-03 is Friday: WK removed (type 2), HOL added (type 1)
        assert active_services_on(sample_feed, date(2026, 7, 3)) == {"HOL"}

    def test_holiday_swap_on_saturday(self, sample_feed) -> None:
        # 2026-07-04 is Saturday: SAT removed, SUN added
        assert active_services_on(sample_feed, date(2026, 7, 4)) == {"SUN"}

    def test_outside_calendar_range(self, sample_feed) -> None:
        assert active_services_on(sample_feed, date(2025, 12, 31)) == set()
        assert active_services_on(sample_feed, date(2027, 1, 1)) == set()

    def test_calendar_dates_only_feed(self, tmp_path: Path) -> None:
        write_feed(
            tmp_path,
            {
                "stops.txt": "stop_id,stop_name\nS1,Start\nS2,End\n",
                "routes.txt": "route_id,route_short_name,route_long_name\nR1,1,Line 1\n",
                "calendar_dates.txt": "service_id,date,exception_type\nEV,20260810,1\n",
                "trips.txt": "route_id,service_id,trip_id,trip_headsign,direction_id,wheelchair_accessible\nR1,EV,T1,Event,0,1\n",
                "stop_times.txt": "trip_id,arrival_time,departure_time,stop_id,stop_sequence,pickup_type\nT1,14:00:00,14:00:00,S1,1,0\nT1,14:30:00,14:30:00,S2,2,0\n",
            },
        )
        feed = load_feed(tmp_path)
        assert active_services_on(feed, date(2026, 8, 10)) == {"EV"}
        assert active_services_on(feed, date(2026, 8, 11)) == set()


class TestNextDepartures:
    def test_basic_weekday_departures(self, sample_feed) -> None:
        # 2026-07-02 is Thursday
        deps = next_departures(
            sample_feed,
            DepartureQuery(stop_id="S1", at=datetime(2026, 7, 2, 7, 50, 0)),
        )
        assert [d.trip_id for d in deps] == ["T_WK_1", "T_WK_2"]
        assert deps[0].departure_at == datetime(2026, 7, 2, 8, 0, 0)
        assert deps[1].departure_at == datetime(2026, 7, 2, 8, 30, 0)

    def test_exact_boundary_time_is_included(self, sample_feed) -> None:
        deps = next_departures(
            sample_feed,
            DepartureQuery(stop_id="S1", at=datetime(2026, 7, 2, 8, 0, 0)),
        )
        assert deps[0].trip_id == "T_WK_1"

    def test_dropoff_only_excluded_by_default(self, sample_feed) -> None:
        deps_default = next_departures(
            sample_feed,
            DepartureQuery(stop_id="S1", at=datetime(2026, 7, 2, 8, 0, 0)),
        )
        assert "T_WK_3" not in [d.trip_id for d in deps_default]

        deps_included = next_departures(
            sample_feed,
            DepartureQuery(
                stop_id="S1",
                at=datetime(2026, 7, 2, 8, 0, 0),
                include_dropoff_only=True,
            ),
        )
        assert [d.trip_id for d in deps_included] == ["T_WK_1", "T_WK_3", "T_WK_2"]

    def test_terminal_stop_is_never_boardable(self, sample_feed) -> None:
        # S3 is the final stop for T_WK_1 and T_WK_3, and start stop for T_WK_2
        deps = next_departures(
            sample_feed,
            DepartureQuery(stop_id="S3", at=datetime(2026, 7, 2, 8, 0, 0)),
        )
        assert [d.trip_id for d in deps] == ["T_WK_2"]

    def test_post_midnight_spillover_from_previous_service_day(self, sample_feed) -> None:
        # 2026-07-11 is Saturday (no holiday exceptions).
        # Friday 2026-07-10 WK service runs T_OWL_FRI with 24:15:00 at S2 and 25:05:00 at S1.
        # Saturday 2026-07-11 SAT service runs T_SAT_1 with 00:20:00 at S1.
        deps = next_departures(
            sample_feed,
            DepartureQuery(stop_id="S1", at=datetime(2026, 7, 11, 0, 10, 0)),
        )
        assert [(d.trip_id, d.service_date, d.gtfs_time, d.departure_at) for d in deps] == [
            ("T_SAT_1", date(2026, 7, 11), "00:20:00", datetime(2026, 7, 11, 0, 20, 0)),
            ("T_OWL_FRI", date(2026, 7, 10), "25:05:00", datetime(2026, 7, 11, 1, 5, 0)),
        ]

    def test_spillover_respects_previous_day_removal_exception(self, sample_feed) -> None:
        # Friday 2026-07-03 had WK removed (holiday). So on Saturday 2026-07-04 at 00:10,
        # Friday's T_OWL_FRI must NOT appear, and Saturday's SAT was also swapped to SUN!
        deps = next_departures(
            sample_feed,
            DepartureQuery(stop_id="S1", at=datetime(2026, 7, 4, 0, 10, 0), window_minutes=120),
        )
        assert deps == []

    def test_window_wraps_into_next_calendar_day(self, sample_feed) -> None:
        # Friday 2026-07-10 at 23:45 with 120-minute window sees:
        # - 23:50 T_OWL_FRI (Fri service)
        # - 00:20 T_SAT_1 (Sat service)
        # - 01:05 T_OWL_FRI (Fri service, 25:05:00)
        deps = next_departures(
            sample_feed,
            DepartureQuery(stop_id="S1", at=datetime(2026, 7, 10, 23, 45, 0), window_minutes=120),
        )
        assert [(d.trip_id, d.departure_at) for d in deps] == [
            ("T_OWL_FRI", datetime(2026, 7, 10, 23, 50, 0)),
            ("T_SAT_1", datetime(2026, 7, 11, 0, 20, 0)),
            ("T_OWL_FRI", datetime(2026, 7, 11, 1, 5, 0)),
        ]

    def test_filters_route_direction_wheelchair_headsign(self, sample_feed) -> None:
        q_route = DepartureQuery(stop_id="S1", at=datetime(2026, 7, 2, 7, 50, 0), route_id="R1")
        assert [d.trip_id for d in next_departures(sample_feed, q_route)] == ["T_WK_1", "T_WK_2"]

        q_dir = DepartureQuery(
            stop_id="S1", at=datetime(2026, 7, 2, 7, 50, 0), route_id="R1", direction_id=1
        )
        assert [d.trip_id for d in next_departures(sample_feed, q_dir)] == ["T_WK_2"]

        q_wc = DepartureQuery(
            stop_id="S1", at=datetime(2026, 7, 2, 7, 50, 0), wheelchair_only=True
        )
        assert [d.trip_id for d in next_departures(sample_feed, q_wc)] == ["T_WK_1"]

        q_head = DepartureQuery(
            stop_id="S1", at=datetime(2026, 7, 2, 7, 50, 0), headsign_contains="return"
        )
        assert [d.trip_id for d in next_departures(sample_feed, q_head)] == ["T_WK_2"]

    def test_limit_and_window_bounds(self, sample_feed) -> None:
        deps = next_departures(
            sample_feed,
            DepartureQuery(stop_id="S1", at=datetime(2026, 7, 2, 7, 50, 0), limit=1),
        )
        assert [d.trip_id for d in deps] == ["T_WK_1"]

        deps_tight = next_departures(
            sample_feed,
            DepartureQuery(stop_id="S1", at=datetime(2026, 7, 2, 7, 50, 0), window_minutes=15),
        )
        assert [d.trip_id for d in deps_tight] == ["T_WK_1"]

    def test_deterministic_tie_breaking(self, tmp_path: Path) -> None:
        write_feed(
            tmp_path,
            {
                "stops.txt": "stop_id,stop_name\nS1,Hub\nS2,End\n",
                "routes.txt": "route_id,route_short_name,route_long_name\nRA,B2,Route B\nRB,A1,Route A\n",
                "calendar.txt": "service_id,monday,tuesday,wednesday,thursday,friday,saturday,sunday,start_date,end_date\nALL,1,1,1,1,1,1,1,20260101,20261231\n",
                "trips.txt": (
                    "route_id,service_id,trip_id,trip_headsign,direction_id,wheelchair_accessible\n"
                    "RA,ALL,T2,B Trip,0,1\n"
                    "RB,ALL,T9,A Trip 9,0,1\n"
                    "RB,ALL,T1,A Trip 1,0,1\n"
                ),
                "stop_times.txt": (
                    "trip_id,arrival_time,departure_time,stop_id,stop_sequence,pickup_type\n"
                    "T2,09:00:00,09:00:00,S1,1,0\nT2,09:10:00,09:10:00,S2,2,0\n"
                    "T9,09:00:00,09:00:00,S1,1,0\nT9,09:10:00,09:10:00,S2,2,0\n"
                    "T1,09:00:00,09:00:00,S1,1,0\nT1,09:10:00,09:10:00,S2,2,0\n"
                ),
            },
        )
        feed = load_feed(tmp_path)
        deps = next_departures(
            feed, DepartureQuery(stop_id="S1", at=datetime(2026, 7, 2, 9, 0, 0))
        )
        # Same time -> route_short_name ascending (A1 before B2), then trip_id ascending (T1 before T9)
        assert [d.trip_id for d in deps] == ["T1", "T9", "T2"]

    def test_validation_errors(self, sample_feed) -> None:
        with pytest.raises(ValueError):
            next_departures(
                sample_feed,
                DepartureQuery(stop_id="UNKNOWN", at=datetime(2026, 7, 2, 8, 0, 0)),
            )
        with pytest.raises(ValueError):
            next_departures(
                sample_feed,
                DepartureQuery(stop_id="S1", at=datetime(2026, 7, 2, 8, 0, 0), limit=0),
            )
        with pytest.raises(ValueError):
            next_departures(
                sample_feed,
                DepartureQuery(stop_id="S1", at=datetime(2026, 7, 2, 8, 0, 0), window_minutes=0),
            )
