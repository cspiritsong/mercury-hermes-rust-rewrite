"""Picklable sample objects for `copying.py`. A separate module, so that pickle can name them."""


def sample_function(*args, **kwargs):
    return False


class Opaque:
    """Equal to another instance, so that a round trip can be judged by equality."""

    def __eq__(self, other):
        return type(other) is Opaque

    def __hash__(self):
        return 7
