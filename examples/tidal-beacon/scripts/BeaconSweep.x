# A sweeping lighthouse beam, turning once every twelve seconds.
TAKE Transform, Time

CREATE BeaconSweep[
    EDIT FLOAT Speed: 30.0

    VOID CREATE Update(FLOAT dt)[
        Transform.Rotate(0, Speed * dt, 0)
    ]
]
