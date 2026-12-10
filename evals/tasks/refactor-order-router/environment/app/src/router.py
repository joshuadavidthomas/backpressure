"""Warehouse selection and carrier routing."""

from __future__ import annotations

from inventory import has_full_stock, total_weight_grams
from models import Order, RouteDecision, Warehouse


def route_order(order: Order, warehouses: list[Warehouse]) -> RouteDecision:
    """Choose the best warehouse and carrier for `order`, or reject with a reason."""
    if not order.items:
        return RouteDecision("rejected", None, None, None, "empty_order")
    else:
        for item in order.items:
            if item.quantity <= 0:
                return RouteDecision("rejected", None, None, None, "invalid_quantity")
            else:
                if item.unit_cents < 0:
                    return RouteDecision("rejected", None, None, None, "invalid_price")

    needs_hazmat = False
    needs_cold = False
    for item in order.items:
        if item.hazmat:
            needs_hazmat = True
        if item.cold_chain:
            needs_cold = True

    if needs_hazmat and order.country != "US":
        return RouteDecision("rejected", None, None, None, "international_hazmat_blocked")

    weight = total_weight_grams(order.items)
    if weight > 50_000:
        if order.customer_tier != "enterprise":
            return RouteDecision("rejected", None, None, None, "overweight_non_enterprise")

    best_wh = None
    best_score = None
    best_carrier = None
    best_days = None

    for wh in warehouses:
        if has_full_stock(wh, order.items):
            if needs_hazmat and not wh.supports_hazmat:
                continue
            else:
                if needs_cold and not wh.supports_cold_chain:
                    continue
                else:
                    same_region = wh.region == order.destination_region
                    if order.expedited:
                        if order.hour_utc <= wh.express_cutoff_hour:
                            if needs_hazmat:
                                carrier = "hazmat_ground"
                                days = 2 if same_region else 4
                            else:
                                if needs_cold:
                                    carrier = "cold_air"
                                    days = 1 if same_region else 2
                                else:
                                    if weight > 20_000:
                                        carrier = "freight_express"
                                        days = 2 if same_region else 3
                                    else:
                                        carrier = "air_express"
                                        days = 1 if same_region else 2
                        else:
                            if needs_hazmat:
                                carrier = "hazmat_ground"
                                days = 3 if same_region else 5
                            else:
                                if needs_cold:
                                    carrier = "cold_air"
                                    days = 2 if same_region else 3
                                else:
                                    carrier = "air_express"
                                    days = 2 if same_region else 3
                    else:
                        if needs_hazmat:
                            carrier = "hazmat_ground"
                            days = 3 if same_region else 6
                        else:
                            if needs_cold:
                                carrier = "cold_ground"
                                days = 2 if same_region else 4
                            else:
                                if order.country != "US":
                                    carrier = "intl_economy"
                                    days = 7 if same_region else 10
                                else:
                                    if weight > 20_000:
                                        carrier = "freight_ground"
                                        days = 4 if same_region else 7
                                    else:
                                        carrier = "ground_standard"
                                        days = 3 if same_region else 5

                    region_penalty = 0 if same_region else 500
                    tier_discount = 100 if order.customer_tier == "enterprise" else 0
                    score = days * 1000 + wh.handling_cents + region_penalty - tier_discount

                    if best_score is None:
                        best_wh = wh
                        best_score = score
                        best_carrier = carrier
                        best_days = days
                    else:
                        if score < best_score:
                            best_wh = wh
                            best_score = score
                            best_carrier = carrier
                            best_days = days
                        elif score == best_score and best_wh is not None:
                            if wh.warehouse_id < best_wh.warehouse_id:
                                best_wh = wh
                                best_score = score
                                best_carrier = carrier
                                best_days = days

    if best_wh is None:
        return RouteDecision("rejected", None, None, None, "no_eligible_warehouse")

    return RouteDecision("routed", best_wh.warehouse_id, best_carrier, best_days, None)
