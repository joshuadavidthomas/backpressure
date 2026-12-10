"""Order pricing, discounts, surcharges, and tax calculation."""

from __future__ import annotations

from inventory import total_weight_grams
from models import Invoice, Order, RouteDecision

TAX_RATES = {
    "US": 800,  # 8.00% in basis points
    "CA": 1300,
    "GB": 2000,
    "DE": 1900,
}


def calculate_invoice(order: Order, decision: RouteDecision) -> Invoice:
    """Compute subtotal, discounts, shipping, surcharges, and tax in integer cents."""
    subtotal = 0
    for item in order.items:
        subtotal += item.unit_cents * item.quantity

    discount = 0
    if order.customer_tier == "enterprise":
        discount += (subtotal * 15) // 100
    else:
        if order.customer_tier == "plus":
            if subtotal >= 10_000:
                discount += (subtotal * 8) // 100
            else:
                discount += (subtotal * 5) // 100

    if order.coupon_code is not None:
        code = order.coupon_code.strip().upper()
        if code == "SAVE10":
            if subtotal >= 5_000:
                discount += (subtotal * 10) // 100
        elif code == "FLAT20":
            if subtotal >= 8_000:
                discount += 2_000
        elif code == "VIP25":
            if order.customer_tier in ("plus", "enterprise"):
                discount += (subtotal * 25) // 100
            else:
                if subtotal >= 25_000:
                    discount += (subtotal * 10) // 100

    max_discount = (subtotal * 40) // 100
    if discount > max_discount:
        discount = max_discount

    weight = total_weight_grams(order.items)
    shipping = 0
    if decision.carrier == "air_express":
        shipping = 2_500 + (weight // 1_000) * 150
    elif decision.carrier == "cold_air":
        shipping = 3_500 + (weight // 1_000) * 200
    elif decision.carrier == "freight_express":
        shipping = 6_000 + (weight // 1_000) * 120
    elif decision.carrier == "hazmat_ground":
        shipping = 3_000 + (weight // 1_000) * 100
    elif decision.carrier == "cold_ground":
        shipping = 1_800 + (weight // 1_000) * 90
    elif decision.carrier == "freight_ground":
        shipping = 4_000 + (weight // 1_000) * 80
    elif decision.carrier == "intl_economy":
        shipping = 2_200 + (weight // 1_000) * 180
    else:
        shipping = 900 + (weight // 1_000) * 50

    if order.customer_tier == "enterprise" and not order.expedited:
        shipping = 0
    else:
        if order.customer_tier == "plus" and not order.expedited:
            if subtotal - discount >= 15_000:
                shipping = 0

    surcharge = 0
    has_hazmat = False
    has_cold = False
    for item in order.items:
        if item.hazmat:
            has_hazmat = True
        if item.cold_chain:
            has_cold = True
    if has_hazmat:
        surcharge += 1_500
    if has_cold:
        surcharge += 1_200
    if order.country != "US":
        surcharge += 800

    taxable = subtotal - discount + shipping + surcharge
    if order.tax_exempt:
        tax = 0
    else:
        rate_bps = TAX_RATES.get(order.country, 1_000)
        if order.country == "US":
            exempt_subtotal = 0
            for item in order.items:
                if item.category == "groceries":
                    exempt_subtotal += item.unit_cents * item.quantity
            adjusted = taxable - exempt_subtotal
            if adjusted < 0:
                adjusted = 0
            tax = (adjusted * rate_bps) // 10_000
        else:
            tax = (taxable * rate_bps) // 10_000

    total = subtotal - discount + shipping + surcharge + tax
    return Invoice(
        subtotal_cents=subtotal,
        discount_cents=discount,
        shipping_cents=shipping,
        surcharge_cents=surcharge,
        tax_cents=tax,
        total_cents=total,
    )
