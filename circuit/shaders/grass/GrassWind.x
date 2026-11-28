TAKE Transform, Time, Math

CREATE GrassWind[
    EDIT FLOAT Speed: 1.4
    EDIT FLOAT Strength: 9.0
    VECTOR BaseRotation: VECTOR()
    FLOAT Phase: 0.0
    FLOAT LengthFactor: 1.0

    VOID CREATE Init()[
        BaseRotation: Transform.Rotation
        Phase: Transform.Position.X * 1.3 + Transform.Position.Z * 0.9
        VECTOR Up: Transform.ToWorldDirection(VECTOR(0, 1, 0))
        LengthFactor: Math.Clamp(Up.Length(), 0.1, 3.0)
    ]

    VOID CREATE Update(FLOAT dt)[
        FLOAT Wave: Math.Sin(Time.Elapsed * Speed + Phase) * Strength * LengthFactor
        Transform.Rotation: BaseRotation + VECTOR(Wave * 0.35, 0, Wave)
    ]
]
