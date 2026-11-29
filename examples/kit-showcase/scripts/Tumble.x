# Rotating geometry: spins on two axes and bobs.
TAKE Transform, Time, Math

CREATE Tumble[
    EDIT FLOAT Speed: 40.0
    VECTOR Start: VECTOR()

    VOID CREATE Init()[
        Start: Transform.Position
    ]

    VOID CREATE Update(FLOAT dt)[
        Transform.Rotate(Speed * 0.6 * dt, Speed * dt, 0)
        Transform.Position: Start + VECTOR(0, Math.Sin(Time.Elapsed * 1.3) * 0.4, 0)
    ]
]
