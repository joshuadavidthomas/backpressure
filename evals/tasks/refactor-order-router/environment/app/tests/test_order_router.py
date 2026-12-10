"""Public regression test suite for order routing and billing."""

from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

from billing import calculate_invoice
from formatter import format_cents, format_summary
from models import Order, OrderItem, RouteDecision, Warehouse
from router import route_order


def make_warehouses() -> list[Warehouse]:
    return [
        Warehouse(
            warehouse_id="WH-EAST",
            region="east",
            stock={"A": 20, "B": 10, "HAZ": 5, "COLD": 8, "HEAVY": 10},
            supports_hazmat=True,
            supports_cold_chain=True,
            express_cutoff_hour=16,
            handling_cents=400,
        ),
        Warehouse(
            warehouse_id="WH-WEST",
            region="west",
            stock={"A": 50, "B": 50, "COLD": 20, "HEAVY": 10},
            supports_hazmat=False,
            supports_cold_chain=True,
            express_cutoff_hour=18,
            handling_cents=250,
        ),
        Warehouse(
            warehouse_id="WH-CENTRAL",
            region="central",
            stock={"A": 50, "B": 50, "HAZ": 10, "HEAVY": 10},
            supports_hazmat=True,
            supports_cold_chain=False,
            express_cutoff_hour=15,
            handling_cents=300,
        ),
    ]


class TestOrderRouting:
    def test_rejects_empty_and_invalid_items(self) -> None:
        whs = make_warehouses()
        empty = Order("O1", "standard", "east", "US", False, 10, ())
        assert route_order(empty, whs).reason == "empty_order"

        bad_qty = Order("O2", "standard", "east", "US", False, 10, (OrderItem("A", 0, 100, "gen"),))
        assert route_order(bad_qty, whs).reason == "invalid_quantity"

        bad_price = Order("O3", "standard", "east", "US", False, 10, (OrderItem("A", 1, -5, "gen"),))
        assert route_order(bad_price, whs).reason == "invalid_price"

    def test_blocks_international_hazmat(self) -> None:
        whs = make_warehouses()
        order = Order(
            "O4", "enterprise", "east", "CA", False, 10, (OrderItem("HAZ", 1, 1000, "chem", hazmat=True),)
        )
        assert route_order(order, whs).reason == "international_hazmat_blocked"

    def test_overweight_allowed_only_for_enterprise(self) -> None:
        whs = make_warehouses()
        heavy = (OrderItem("HEAVY", 6, 1000, "gear", weight_grams=10_000),)
        std = Order("O5", "standard", "west", "US", False, 10, heavy)
        assert route_order(std, whs).reason == "overweight_non_enterprise"

        ent = Order("O6", "enterprise", "west", "US", False, 10, heavy)
        dec = route_order(ent, whs)
        assert dec == RouteDecision("routed", "WH-WEST", "freight_ground", 4, None)

    def test_expedited_before_and_after_cutoff(self) -> None:
        whs = make_warehouses()
        items = (OrderItem("A", 2, 1000, "gen"),)
        early = Order("O7", "standard", "east", "US", True, 15, items)
        assert route_order(early, whs) == RouteDecision("routed", "WH-EAST", "air_express", 1, None)

        late = Order("O8", "standard", "east", "US", True, 17, items)
        assert route_order(late, whs) == RouteDecision("routed", "WH-EAST", "air_express", 2, None)

    def test_hazmat_and_cold_chain_capability_filtering(self) -> None:
        whs = make_warehouses()
        both = (
            OrderItem("HAZ", 1, 2000, "chem", hazmat=True),
            OrderItem("COLD", 1, 1500, "food", cold_chain=True),
        )
        order = Order("O9", "plus", "west", "US", True, 14, both)
        # Only WH-EAST supports both hazmat and cold chain
        assert route_order(order, whs) == RouteDecision("routed", "WH-EAST", "hazmat_ground", 4, None)

    def test_cold_chain_ground_and_air(self) -> None:
        whs = make_warehouses()
        cold = (OrderItem("COLD", 2, 1000, "food", cold_chain=True),)
        ground = Order("O10", "standard", "west", "US", False, 12, cold)
        assert route_order(ground, whs) == RouteDecision("routed", "WH-WEST", "cold_ground", 2, None)

        air = Order("O11", "standard", "west", "US", True, 19, cold)
        assert route_order(air, whs) == RouteDecision("routed", "WH-WEST", "cold_air", 2, None)

    def test_international_standard_routing(self) -> None:
        whs = make_warehouses()
        order = Order("O12", "standard", "west", "GB", False, 12, (OrderItem("A", 1, 2000, "gen"),))
        assert route_order(order, whs) == RouteDecision("routed", "WH-WEST", "intl_economy", 7, None)

    def test_freight_express_over_20kg_before_cutoff(self) -> None:
        whs = make_warehouses()
        order = Order(
            "O13", "plus", "west", "US", True, 12, (OrderItem("HEAVY", 3, 1000, "gear", weight_grams=8_000),)
        )
        assert route_order(order, whs) == RouteDecision("routed", "WH-WEST", "freight_express", 2, None)

    def test_tie_breaking_uses_warehouse_id(self) -> None:
        whs = [
            Warehouse("WH-B", "east", {"A": 5}, handling_cents=300),
            Warehouse("WH-A", "east", {"A": 5}, handling_cents=300),
        ]
        order = Order("O14", "standard", "east", "US", False, 10, (OrderItem("A", 1, 1000, "gen"),))
        assert route_order(order, whs).warehouse_id == "WH-A"

    def test_no_eligible_warehouse(self) -> None:
        whs = make_warehouses()
        order = Order("O15", "standard", "east", "US", False, 10, (OrderItem("MISSING", 1, 100, "gen"),))
        assert route_order(order, whs).reason == "no_eligible_warehouse"


class TestBilling:
    def test_standard_us_order_with_save10_coupon(self) -> None:
        order = Order(
            "B1",
            "standard",
            "east",
            "US",
            False,
            10,
            (OrderItem("A", 2, 3_000, "electronics", weight_grams=1_000),),
            coupon_code="save10",
        )
        dec = RouteDecision("routed", "WH-EAST", "ground_standard", 3)
        inv = calculate_invoice(order, dec)
        # subtotal=6000, discount=600, shipping=900+2*50=1000, surcharge=0, taxable=6400, tax=512
        assert inv.subtotal_cents == 6_000
        assert inv.discount_cents == 600
        assert inv.shipping_cents == 1_000
        assert inv.surcharge_cents == 0
        assert inv.tax_cents == 512
        assert inv.total_cents == 6_912

    def test_enterprise_discount_cap_and_free_standard_shipping(self) -> None:
        order = Order(
            "B2",
            "enterprise",
            "east",
            "US",
            False,
            10,
            (OrderItem("A", 2, 10_000, "electronics", weight_grams=500),),
            coupon_code="VIP25",
        )
        dec = RouteDecision("routed", "WH-EAST", "ground_standard", 3)
        inv = calculate_invoice(order, dec)
        # 15% + 25% = 40% cap -> 8000 discount, free standard shipping for enterprise
        assert inv.discount_cents == 8_000
        assert inv.shipping_cents == 0
        assert inv.tax_cents == (12_000 * 800) // 10_000

    def test_plus_free_shipping_threshold_and_groceries_us_tax_exemption(self) -> None:
        order = Order(
            "B3",
            "plus",
            "west",
            "US",
            False,
            10,
            (
                OrderItem("G", 1, 10_000, "groceries", cold_chain=True, weight_grams=2_000),
                OrderItem("E", 1, 10_000, "electronics", weight_grams=1_000),
            ),
            coupon_code="FLAT20",
        )
        dec = RouteDecision("routed", "WH-WEST", "cold_ground", 2)
        inv = calculate_invoice(order, dec)
        # subtotal=20000, plus>=10000 => 8% (1600) + FLAT20 (2000) = 3600
        # subtotal - discount = 16400 >= 15000 => free shipping for plus non-expedited
        # surcharge = 1200 (cold)
        # taxable = 16400 + 0 + 1200 = 17600, minus 10000 US groceries = 7600 => tax = 608
        assert inv.discount_cents == 3_600
        assert inv.shipping_cents == 0
        assert inv.surcharge_cents == 1_200
        assert inv.tax_cents == 608
        assert inv.total_cents == 18_208

    def test_international_surcharge_and_tax(self) -> None:
        order = Order(
            "B4",
            "standard",
            "west",
            "DE",
            False,
            10,
            (OrderItem("G", 1, 10_000, "groceries", weight_grams=1_500),),
        )
        dec = RouteDecision("routed", "WH-WEST", "intl_economy", 7)
        inv = calculate_invoice(order, dec)
        # shipping = 2200 + 1*180 = 2380, surcharge = 800 (intl), DE tax 19% on full 13180 = 2504
        assert inv.shipping_cents == 2_380
        assert inv.surcharge_cents == 800
        assert inv.tax_cents == (13_180 * 1_900) // 10_000

    def test_tax_exempt_and_vip25_standard_customer(self) -> None:
        order = Order(
            "B5",
            "standard",
            "east",
            "US",
            True,
            10,
            (OrderItem("A", 1, 30_000, "electronics", hazmat=True, weight_grams=1_000),),
            coupon_code="VIP25",
            tax_exempt=True,
        )
        dec = RouteDecision("routed", "WH-EAST", "hazmat_ground", 2)
        inv = calculate_invoice(order, dec)
        assert inv.discount_cents == 3_000
        assert inv.shipping_cents == 3_100
        assert inv.surcharge_cents == 1_500
        assert inv.tax_cents == 0
        assert inv.total_cents == 31_600


def test_formatting() -> None:
    order = Order("F1", "standard", "east", "US", False, 10, (OrderItem("A", 1, 500, "gen"),))
    dec = RouteDecision("routed", "WH-EAST", "ground_standard", 3)
    inv = calculate_invoice(order, dec)
    assert format_cents(inv.total_cents) == "$15.12"
    assert format_summary(order, dec, inv) == "Order F1: WH-EAST via ground_standard (3d) total=$15.12"
    rej = RouteDecision("rejected", None, None, None, "empty_order")
    assert format_summary(order, rej, None) == "Order F1: REJECTED (empty_order)"
