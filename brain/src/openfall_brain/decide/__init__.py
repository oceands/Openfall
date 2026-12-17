"""Fast Decision Model router (`openai`, `structured:<provider>`, `local`)."""

from openfall_brain.decide.router import DECIDE_JSON_SCHEMA, DecideResult, DecideRouter

__all__ = ["DECIDE_JSON_SCHEMA", "DecideResult", "DecideRouter"]
