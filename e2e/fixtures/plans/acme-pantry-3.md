---
issue: acme/pantry#3
title: Show the basket total in the header
spend_cap_usd: 5
attempt_limit: 3
---

# Show the basket total in the header

## Affected parts

| Node | Status | What changes | Seams |
| --- | --- | --- | --- |
| pantry-web | affected | header reads `/api/basket` | pantry-web-api |
| pantry-api | affected | `/api/basket` endpoint | pantry-web-api |

## O-rows

| Seam | Breaks like | Signal | Panel | Owner |
| --- | --- | --- | --- | --- |
| pantry-web-api | header shows an old total | browser error counter `pantry.web.basket_failed` | Pantry | pantry-api |
