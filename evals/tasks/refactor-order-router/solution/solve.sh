#!/usr/bin/env bash
set -euo pipefail

cat > /app/src/router.py <<'PY'
"""Warehouse selection and carrier routing."""

from __future__ import annotations

from dataclasses import dataclass

from inventory import has_full_stock, total_weight_grams
from models import Order, RouteDecision, Warehouse


@dataclass(frozen=True)
class _ShipmentRequirements:
    needs_hazmat: bool
    needs_cold: bool
    weight_grams: int


def _validate_order(order: Order) -> str | None:
    if not order.items:
        return "empty_order"
    if any(item.quantity <= 0 for item in order.items):
        return "invalid_quantity"
    if any(item.unit_cents < 0 for item in order.items):
        return "invalid_price"
    return None


def _shipment_requirements(order: Order) -> _ShipmentRequirements:
    return _ShipmentRequirements(
        needs_hazmat=any(item.hazmat for item in order.items),
        needs_cold=any(item.cold_chain for item in order.items),
        weight_grams=total_weight_grams(order.items),
    )


def _check_policy(order: Order, reqs: _ShipmentRequirements) -> str | None:
    if reqs.needs_hazmat and order.country != "US":
        return "international_hazmat_blocked"
    if reqs.weight_grams > 50_000 and order.customer_tier != "enterprise":
        return "overweight_non_enterprise"
    return None


def _is_eligible(warehouse: Warehouse, order: Order, reqs: _ShipmentRequirements) -> bool:
    if not has_full_stock(warehouse, order.items):
        return False
    if reqs.needs_hazmat and not warehouse.supports_hazmat:
        return False
    if reqs.needs_cold and not warehouse.supports_cold_chain:
        return False
    return True


def _select_expedited_carrier(
    reqs: _ShipmentRequirements, same_region: bool, before_cutoff: bool
) -> tuple[str, int]:
    delay = 0 if before_cutoff else 1
    if reqs.needs_hazmat:
        return "hazmat_ground", (2 if same_region else 4) + delay
    if reqs.needs_cold:
        return "cold_air", (1 if same_region else 2) + delay
    if before_cutoff and reqs.weight_grams > 20_000:
        return "freight_express", 2 if same_region else 3
    return "air_express", (1 if same_region else 2) + delay


def _select_standard_carrier(
    order: Order, reqs: _ShipmentRequirements, same_region: bool
) -> tuple[str, int]:
    if reqs.needs_hazmat:
        return "hazmat_ground", 3 if same_region else 6
    if reqs.needs_cold:
        return "cold_ground", 2 if same_region else 4
    if order.country != "US":
        return "intl_economy", 7 if same_region else 10
    if reqs.weight_grams > 20_000:
        return "freight_ground", 4 if same_region else 7
    return "ground_standard", 3 if same_region else 5


def _score_candidate(
    warehouse: Warehouse, order: Order, reqs: _ShipmentRequirements
) -> tuple[int, str, str, int]:
    same_region = warehouse.region == order.destination_region
    if order.expedited:
        before_cutoff = order.hour_utc <= warehouse.express_cutoff_hour
        carrier, days = _select_expedited_carrier(reqs, same_region, before_cutoff)
    else:
        carrier, days = _select_standard_carrier(order, reqs, same_region)

    region_penalty = 0 if same_region else 500
    tier_discount = 100 if order.customer_tier == "enterprise" else 0
    score = days * 1000 + warehouse.handling_cents + region_penalty - tier_discount
    return score, warehouse.warehouse_id, carrier, days


def route_order(order: Order, warehouses: list[Warehouse]) -> RouteDecision:
    """Choose the best warehouse and carrier for `order`, or reject with a reason."""
    reqs = _shipment_requirements(order)
    rejection = _validate_order(order) or _check_policy(order, reqs)
    if rejection is not None:
        return RouteDecision("rejected", None, None, None, rejection)

    candidates = [
        _score_candidate(wh, order, reqs)
        for wh in warehouses
        if _is_eligible(wh, order, reqs)
    ]
    if not candidates:
        return RouteDecision("rejected", None, None, None, "no_eligible_warehouse")

    _, warehouse_id, carrier, days = min(candidates, key=lambda c: (c[0], c[1]))
    return RouteDecision("routed", warehouse_id, carrier, days, None)
PY

cat > /app/src/billing.py <<'PY'
"""Order pricing, discounts, surcharges, and tax calculation."""

from __future__ import annotations

from inventory import total_weight_grams
from models import Invoice, Order, RouteDecision

TAX_RATES: dict[str, int] = {
    "US": 800,
    "CA": 1300,
    "GB": 2000,
    "DE": 1900,
}

CARRIER_RATES: dict[str, tuple[int, int]] = {
    "air_express": (2_500, 150),
    "cold_air": (3_500, 200),
    "freight_express": (6_000, 120),
    "hazmat_ground": (3_000, 100),
    "cold_ground": (1_800, 90),
    "freight_ground": (4_000, 80),
    "intl_economy": (2_200, 180),
}
DEFAULT_CARRIER_RATE = (900, 50)


def _tier_discount(tier: str, subtotal: int) -> int:
    if tier == "enterprise":
        return (subtotal * 15) // 100
    if tier == "plus":
        rate = 8 if subtotal >= 10_000 else 5
        return (subtotal * rate) // 100
    return 0


def _coupon_discount(order: Order, subtotal: int) -> int:
    if order.coupon_code is None:
        return 0
    code = order.coupon_code.strip().upper()
    if code == "SAVE10" and subtotal >= 5_000:
        return (subtotal * 10) // 100
    if code == "FLAT20" and subtotal >= 8_000:
        return 2_000
    if code == "VIP25":
        if order.customer_tier in ("plus", "enterprise"):
            return (subtotal * 25) // 100
        if subtotal >= 25_000:
            return (subtotal * 10) // 100
    return 0


def _shipping_cents(order: Order, decision: RouteDecision, net_subtotal: int) -> int:
    if not order.expedited:
        if order.customer_tier == "enterprise":
            return 0
        if order.customer_tier == "plus" and net_subtotal >= 15_000:
            return 0
    base, per_kg = CARRIER_RATES.get(decision.carrier or "", DEFAULT_CARRIER_RATE)
    return base + (total_weight_grams(order.items) // 1_000) * per_kg


def _surcharge_cents(order: Order) -> int:
    surcharge = 0
    if any(item.hazmat for item in order.items):
        surcharge += 1_500
    if any(item.cold_chain for item in order.items):
        surcharge += 1_200
    if order.country != "US":
        surcharge += 800
    return surcharge


def _tax_cents(order: Order, taxable: int) -> int:
    if order.tax_exempt:
        return 0
    rate_bps = TAX_RATES.get(order.country, 1_000)
    if order.country == "US":
        exempt = sum(
            item.unit_cents * item.quantity
            for item in order.items
            if item.category == "groceries"
        )
        taxable = max(0, taxable - exempt)
    return (taxable * rate_bps) // 10_000


def calculate_invoice(order: Order, decision: RouteDecision) -> Invoice:
    """Compute subtotal, discounts, shipping, surcharges, and tax in integer cents."""
    subtotal = sum(item.unit_cents * item.quantity for item in order.items)
    raw_discount = _tier_discount(order.customer_tier, subtotal) + _coupon_discount(order, subtotal)
    discount = min(raw_discount, (subtotal * 40) // 100)
    shipping = _shipping_cents(order, decision, subtotal - discount)
    surcharge = _surcharge_cents(order)
    taxable = subtotal - discount + shipping + surcharge
    tax = _tax_cents(order, taxable)
    return Invoice(
        subtotal_cents=subtotal,
        discount_cents=discount,
        shipping_cents=shipping,
        surcharge_cents=surcharge,
        tax_cents=tax,
        total_cents=taxable + tax,
    )
PY
