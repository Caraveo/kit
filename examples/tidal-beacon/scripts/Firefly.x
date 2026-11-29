# Fireflies dart, pause, change direction, and bob around the lantern base.
TAKE Transform, Time, Math

CREATE Firefly[
    EDIT FLOAT Radius: 2.8
    EDIT FLOAT Speed: 1.0
    EDIT FLOAT Phase: 0.0
    EDIT FLOAT Height: 0.85
    VECTOR Center: VECTOR()

    VOID CREATE Init()[
        Center: Transform.Position
    ]

    VOID CREATE Update(FLOAT dt)[
        FLOAT A: Time.Elapsed * Speed + Phase
        FLOAT X: Math.Sin(A) * Radius + Math.Sin(A * 3.7 + Phase * 2.1) * 0.72 + Math.Sin(A * 7.9) * 0.24
        FLOAT Z: Math.Cos(A * 0.83 + Phase) * Radius * 0.72 + Math.Sin(A * 4.3 + Phase * 1.8) * 0.85
        FLOAT Y: Math.Sin(A * 2.4 + Phase) * Height + Math.Sin(A * 5.7 + Phase * 2.8) * 0.34
        Transform.Position: Center + VECTOR(X, Y, Z)
    ]
]
