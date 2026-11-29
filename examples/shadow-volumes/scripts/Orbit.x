# Turns this pivot around its vertical axis. Children (a sun, lamps, a
# walking figure) circle with it.
TAKE Transform

CREATE Orbit[
    EDIT FLOAT Speed: 10.0

    VOID CREATE Update(FLOAT dt)[
        Transform.Rotate(0, Speed * dt, 0)
    ]
]
